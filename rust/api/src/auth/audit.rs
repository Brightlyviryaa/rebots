//! The record of what people did to credentials and security settings. Mirrors
//! `packages/db/src/account/security-events.ts` and `audit-events.ts`.

use std::net::IpAddr;

use rakazo_contract::value::Value;
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, prefix};
use rakazo_core::logging::redact_map;
use rakazo_core::logging::{Level, Logger};
use rakazo_db::error::Error;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;
use rakazo_db::{Database, row_id};
use serde_json::Map;

use super::audited::PROCEDURES;
use super::session::Actor;

type Metadata = Map<String, serde_json::Value>;

const MAX_KEYS: usize = 16;
const MAX_VALUE: usize = 200;
/// Parts of a key that could carry what a person said or a secret. Such a key is never stored,
/// whatever its value.
const CONTENT: [&str; 18] = [
    "content",
    "message",
    "prompt",
    "body",
    "text",
    "answer",
    "instruction",
    "password",
    "passwd",
    "secret",
    "token",
    "cookie",
    "authorization",
    "credential",
    "api_key",
    "apikey",
    "code",
    "email",
];
/// Someone who belongs to an organization only through Spaces they were invited to.
const GUEST: &str = "guest";
/// Kinds of item that live in a person's vault.
const VAULT_ITEMS: [&str; 2] = ["vault_credential", "bot_secret"];
/// What an organization may read about a vault item that is not its own.
const FIELDS_FOR_OTHERS: [&str; 4] = ["procedure", "kind", "scope", "tool"];

/// Where a request came from.
#[derive(Clone)]
pub struct Caller {
    pub ip: IpAddr,
    pub user_agent: Option<String>,
}

/// Something a signed-in person did to a credential or a security setting.
pub struct Event {
    pub name: &'static str,
    pub metadata: Metadata,
}

/// Identifiers, kinds and outcomes only, without anything that reads like content.
fn stored(metadata: &Metadata) -> Metadata {
    let mut kept = Metadata::new();
    for (key, value) in metadata {
        if kept.len() >= MAX_KEYS {
            break;
        }
        let name = key.to_lowercase();
        if length(key) > 64 || CONTENT.iter().any(|part| name.contains(part)) {
            continue;
        }
        let value = match value {
            serde_json::Value::String(text) => prefix(text, MAX_VALUE).into(),
            serde_json::Value::Array(_) | serde_json::Value::Object(_) => continue,
            plain => plain.clone(),
        };
        kept.insert(key.clone(), value);
    }
    // An email or key pasted where an id belongs is still taken out.
    redact_map(kept)
}

/// The event for a procedure that just succeeded, when it is recorded. An answer that says
/// nothing was removed is not a deletion.
pub fn procedure_event(path: &str, input: &Value, output: &Value) -> Option<Event> {
    let procedure = path.replace('/', ".");
    let audited = PROCEDURES
        .iter()
        .find(|audited| audited.procedure == procedure)?;
    if output.at("removed") == &Value::Bool(false) {
        return None;
    }
    let mut metadata = Metadata::new();
    metadata.insert("procedure".into(), procedure.as_str().into());
    if let Some(kind) = audited.kind {
        metadata.insert("kind".into(), kind.into());
    }
    for field in audited.fields {
        let mut value = input;
        for key in field.split('.') {
            value = value.at(key);
        }
        if matches!(value, Value::String(_) | Value::Bool(_) | Value::Null) {
            let name = field.rsplit('.').next().unwrap_or(field);
            metadata.insert(name.to_owned(), value.clone().into());
        }
    }
    match procedure.as_str() {
        "deployment.update" => {
            let fields = input.as_object().into_iter().flat_map(|input| input.iter());
            let mut changed: Vec<_> = fields
                .filter(|(_, value)| !value.is_undefined())
                .map(|(key, _)| key)
                .collect();
            changed.sort_unstable();
            metadata.insert("changed".into(), changed.join(",").into());
        }
        "mcp.assignments.approve" => {
            metadata.insert("decision".into(), "allow".into());
        }
        "mcp.assignments.dismiss" => {
            metadata.insert("decision".into(), "deny".into());
        }
        _ => {}
    }
    Some(Event {
        name: audited.event,
        metadata,
    })
}

/// Records what a person did: a line in the log, a row that is only ever added, and a row in the
/// audit log of the organization it happened in. A failed write is logged and nothing more,
/// because the change it records is already made.
pub async fn record(db: &Database, log: &Logger, actor: &Actor, caller: &Caller, event: &Event) {
    let agent = caller.user_agent.as_deref();
    let agent = agent.filter(|agent| !agent.is_empty());
    let row = Row {
        actor,
        ip: caller.ip.to_string(),
        user_agent: agent.map(|agent| prefix(agent, 512).to_owned()),
        event,
        metadata: stored(&event.metadata),
    };
    let mut fields = vec![
        ("security.event.type", event.name.into()),
        ("user.id", actor.user_id.as_str().into()),
        ("space.id", actor.space_id.as_str().into()),
        ("client.ip", row.ip.as_str().into()),
    ];
    if let Some(agent) = &row.user_agent {
        fields.push(("user_agent.original", agent.as_str().into()));
    }
    fields.push(("security.event.metadata", row.metadata.clone().into()));
    log.emit(Level::Info, "security.event", None, &fields);
    if let Err(failure) = row.append_event(db).await {
        log.error("security.event.write_failed", &failure, &[]);
    }
    // A change to the whole deployment belongs to no organization.
    if event.name == "deployment.settings.changed" {
        return;
    }
    if let Err(failure) = row.append_audit(db).await {
        let fields = [
            ("audit.event.action", event.name.into()),
            (
                "audit.event.actor",
                format!("user:{}", actor.user_id).into(),
            ),
            ("audit.event.space_id", actor.space_id.as_str().into()),
            ("audit.event.outcome", "success".into()),
            ("audit.event.metadata", row.metadata.clone().into()),
        ];
        log.error("audit.event.write_failed", &failure, &fields);
    }
}

struct Row<'a> {
    actor: &'a Actor,
    ip: String,
    user_agent: Option<String>,
    event: &'a Event,
    metadata: Metadata,
}

/// One organization whose audit log gets the event.
#[derive(Debug, PartialEq)]
struct Landing {
    organization: String,
    /// It may not read which vault item the event is about.
    withheld: bool,
    /// It is the person's own, which learns no name of the Space.
    own: bool,
}

/// Where an event lands. An event about an account vault item is its person's own: it lands in
/// their own organization, or without the item's name in the Space's when they own none. An event
/// about a Space vault item stays in the Space's organization, and names the item only when the
/// person is a full member there. Any other event lands in the Space's organization.
fn landing(space: String, own: Option<String>, outsider: bool, account_item: bool) -> Landing {
    match own {
        Some(organization) => Landing {
            organization,
            withheld: false,
            own: true,
        },
        None => Landing {
            organization: space,
            withheld: outsider || account_item,
            own: false,
        },
    }
}

impl Row<'_> {
    async fn append_event(&self, db: &Database) -> Result<(), Failure> {
        let id = row_id::create()?;
        let metadata = serde_json::Value::from(self.metadata.clone());
        // An event is never lost to the caller's own scope; the table is only read as system.
        db.system("append a security event")
            .execute(
                r#"INSERT INTO "security_events" ("id", "type", "userId", "spaceId", "ip", "userAgent", "metadata", "createdAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8)"#,
                &[
                    &id,
                    &self.event.name,
                    &self.actor.user_id,
                    &self.actor.space_id,
                    &self.ip,
                    &self.user_agent,
                    &metadata,
                    &Timestamp::now(),
                ],
            )
            .await?;
        Ok(())
    }

    async fn append_audit(&self, db: &Database) -> Result<(), Failure> {
        let system = db.system("append an audit event");
        let Actor { user_id, space_id } = self.actor;
        let found = system
            .first(
                r#"SELECT space."organizationId", space."name",
                    (SELECT "email" FROM "user" WHERE "id" = $2),
                    (SELECT "role" FROM "member" WHERE "organizationId" = space."organizationId" AND "userId" = $2)
                FROM "spaces" AS space WHERE space."id" = $1"#,
                &[space_id, user_id],
            )
            .await?;
        // Without the Space, no organization's log has a place for it.
        let Some(found) = found else { return Ok(()) };
        let read = |index| {
            found
                .try_get::<_, Option<String>>(index)
                .map_err(Error::from)
        };
        let kind = self
            .event
            .metadata
            .get("kind")
            .and_then(|kind| kind.as_str());
        let vault = kind.is_some_and(|kind| VAULT_ITEMS.contains(&kind));
        let account = self
            .event
            .metadata
            .get("scope")
            .is_some_and(|scope| scope == "account");
        let account_item = vault && account;
        let own = if account_item {
            owned_organization(&system, user_id).await?
        } else {
            None
        };
        let outsider = vault && read(3)?.is_none_or(|role| role == GUEST);
        let landing = landing(read(0)?.unwrap_or_default(), own, outsider, account_item);
        let space_name = read(1)?.filter(|name| !landing.own && !name.is_empty());
        let mut metadata = self.event.metadata.clone();
        if landing.withheld {
            metadata.retain(|key, _| FIELDS_FOR_OTHERS.contains(&key.as_str()));
        }
        let metadata = serde_json::Value::from(stored(&metadata));
        let label = read(2)?.map(|email| prefix(&email, 200).to_owned());
        system
            .execute(
                r#"INSERT INTO "audit_events" ("id", "organizationId", "spaceId", "spaceName", "actorType", "actorId",
                    "actorLabel", "action", "targetType", "outcome", "ip", "userAgent", "metadata", "createdAt")
                VALUES ($1, $2, $3, $4, 'user', $5, $6, $7, $8, 'success', $9, $10, $11, $12)"#,
                &[
                    &row_id::create()?,
                    &landing.organization,
                    space_id,
                    &space_name.map(|name| prefix(&name, 200).to_owned()),
                    user_id,
                    &label,
                    &self.event.name,
                    &kind,
                    &self.ip,
                    &self.user_agent,
                    &metadata,
                    &Timestamp::now(),
                ],
            )
            .await?;
        Ok(())
    }
}

/// The oldest organization a person owns that is not being deleted.
async fn owned_organization(db: &impl Queries, user_id: &str) -> Result<Option<String>, Error> {
    let rows = db
        .rows(
            r#"SELECT "organizationId", "role" FROM "member" WHERE "userId" = $1 AND EXISTS (
                SELECT 1 FROM "spaces" AS space WHERE space."organizationId" = "member"."organizationId"
                    AND space."isDefault" AND space."deletingAt" IS NULL)
            ORDER BY "createdAt""#,
            &[&user_id],
        )
        .await?;
    for row in rows {
        let role: String = row.try_get(1)?;
        if role.split(',').any(|role| role.trim() == "owner") {
            return Ok(Some(row.try_get(0)?));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rakazo_contract::value::Object;

    fn object(entries: Vec<(&str, Value)>) -> Value {
        entries.into_iter().collect::<Object>().into()
    }

    #[test]
    fn records_choices_and_never_what_was_typed() {
        let limit = object(vec![
            ("amount", 5_000.into()),
            ("currency", "usd".into()),
            ("period", "week".into()),
        ]);
        let input = object(vec![("limit", limit)]);
        let event = procedure_event("spendingLimit/set", &input, &Value::Undefined).unwrap();
        assert_eq!(event.name, "approval.policy.changed");
        assert_eq!(
            serde_json::Value::Object(event.metadata),
            serde_json::json!({
                "procedure": "spendingLimit.set", "kind": "spending_limit",
                "currency": "usd", "period": "week",
            })
        );
        let kept = object(vec![("removed", false.into())]);
        assert!(procedure_event("apiKeys/revoke", &input, &kept).is_none());
        assert!(procedure_event("pins/list", &input, &Value::Undefined).is_none());

        let odd =
            serde_json::json!({"accessToken": "x", "id": "someone@example.com", "nested": {}});
        let kept = stored(odd.as_object().unwrap());
        assert_eq!(kept.len(), 1);
        assert!(!kept["id"].to_string().contains("example.com"));
    }

    #[test]
    fn a_vault_item_is_named_only_where_it_belongs() {
        let at = |own: Option<&str>, outsider, account| {
            let landing = landing("space".into(), own.map(str::to_owned), outsider, account);
            (landing.organization, landing.withheld)
        };
        assert_eq!(at(Some("own"), true, true), ("own".into(), false));
        assert_eq!(at(None, false, true), ("space".into(), true));
        assert_eq!(at(None, true, false), ("space".into(), true));
        assert_eq!(at(None, false, false), ("space".into(), false));
    }
}
