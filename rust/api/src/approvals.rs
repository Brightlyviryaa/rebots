//! What a member's bots may do without asking, the account's copy or the Space's own. Mirrors
//! `packages/db/src/bots/approval-settings.ts`.

use std::sync::LazyLock;

use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json, trim};
use rakazo_db::Row;
use rakazo_db::query::{Isolation, Options, Queries, Scoped, Transaction};
use rakazo_db::row_id;
use rakazo_db::text::stored;
use rakazo_db::value::{Param, Timestamp};
use regress::Regex;

use crate::auth::session::Actor;
use crate::organizations::lock;
use crate::rpc::error::Error;
use crate::spaces::overrides::{Holder, Setting, lock_settings};

pub const ALWAYS_ALLOW: &str = "always_allow";
/// The start of a rule's value that names one action of one connection.
pub const ACTION: &str = "connection-tool:";

/// Tools the owner decides on every time: what they do is final, or reaches a stranger.
const ASKED_EACH_TIME: [&str; 6] = [
    "claim_email_address",
    "skill_delete",
    "place_call",
    "respond_agent_connection",
    "set_child_instructions",
    "suggest_approval_rule",
];
/// Tools that go on with something whose own approval was asked before.
static CONTINUES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^(?:resume|installed\.resume(?:\.\d+)?|(?:installed\.)?installed__[^.]+__resume(?:\.\d+)?|(?:mcp\.)?mcp__[^.]+__resume(?:\.\d+)?)$",
    )
    .ok()
});

/// Whether a tool can be allowed for good.
pub fn can_always_run(tool: &str) -> bool {
    let name = trim(tool).to_lowercase();
    let continues = CONTINUES
        .as_ref()
        .is_none_or(|continues| continues.find(&name).is_some());
    !ASKED_EACH_TIME.contains(&name.as_str()) && !continues
}

/// What tells two rules of a kind apart. An action keeps its case, and the name its connection is
/// shown by does not count.
fn target(contract: &Contract, kind: &str, value: &str) -> String {
    let action = value
        .strip_prefix(ACTION)
        .filter(|_| kind == "connection_tool")
        .and_then(|json| parse_json::<Value>(json).ok())
        .and_then(|action| contract.shape("approval/action", &action).ok());
    match action {
        Some(action) => {
            let parts = ["connectionId", "path"].map(|part| action.at(part).as_str());
            json_text(&parts)
        }
        None => value.to_lowercase(),
    }
}

/// The copy a caller saw when they made their choice.
pub struct Expected<'a> {
    pub space_id: &'a str,
    pub holder: Option<Holder>,
}

/// Which copy a write is for.
#[derive(Default)]
pub struct Wanted<'a> {
    pub holder: Option<Holder>,
    pub expected: Option<Expected<'a>>,
}

fn changed() -> ClientError {
    let message = "Approval rules changed. Try again.";
    ClientError::new(Kind::Conflict, message).with_code("APPROVAL_RULES_CHANGED")
}

fn not_allowed(what: &str) -> ClientError {
    let message = format!("Your organization does not allow {what}.");
    ClientError::new(Kind::Forbidden, message)
}

impl Wanted<'_> {
    async fn hold(&self, tx: &Transaction, actor: &Actor) -> Result<Holder, Error> {
        let expected = self.expected.as_ref();
        if expected.is_some_and(|seen| self.holder.is_some() && self.holder != seen.holder) {
            return Err(changed().into());
        }
        lock_settings(tx, actor).await?;
        let asked = self.holder.filter(|_| expected.is_none());
        let holder = in_use(tx, actor, asked).await?;
        match expected {
            Some(seen) if seen.space_id != actor.space_id || seen.holder != Some(holder) => {
                Err(changed().into())
            }
            _ => Ok(holder),
        }
    }
}

async fn in_use(db: &impl Queries, actor: &Actor, asked: Option<Holder>) -> Result<Holder, Error> {
    Holder::in_use(db, actor, Setting::Confirmations, asked).await
}

/// Whether the Space's organization allows something, by the name of its setting.
async fn organization_allows(
    db: &impl Queries,
    space_id: &str,
    setting: &str,
) -> Result<bool, Error> {
    let sql = format!(
        r#"SELECT organization."{setting}" FROM "spaces" AS space
            JOIN "organization" AS organization ON organization."id" = space."organizationId"
            WHERE space."id" = $1"#
    );
    let row = db.first(&sql, &[&space_id]).await?;
    let row = row.ok_or_else(|| Failure::new("The Space has no organization"))?;
    Ok(row.try_get(0)?)
}

/// Whether the Space's organization lets members allow an action for good.
pub async fn allows_for_good(db: &impl Queries, space_id: &str) -> Result<bool, Error> {
    organization_allows(db, space_id, FOR_GOOD).await
}

const FOR_GOOD: &str = "allowPermanentApprovals";
const NEVER_ASK: &str = "allowNeverAsk";

pub struct Rule {
    pub id: String,
    pub effect: String,
    pub kind: String,
    pub value: String,
    pub created_at: Timestamp,
}

const RULE: &str = r#""id", "effect", "matchKind", "matchValue", "createdAt""#;

impl Rule {
    fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            effect: row.try_get(1)?,
            kind: row.try_get(2)?,
            value: row.try_get(3)?,
            created_at: row.try_get(4)?,
        })
    }
}

/// Where a holder's rules are: the table, and which of its rows are the member's, with the
/// Space as `$1` and the member as `$2`.
fn rules_of(holder: Holder) -> (&'static str, &'static str) {
    match holder {
        Holder::Account => (
            "user_action_approval_rules",
            r#"$1::text IS NOT NULL AND "userId" = $2"#,
        ),
        Holder::Space => (
            "action_approval_rules",
            r#""spaceId" = $1 AND "createdByUserId" = $2"#,
        ),
    }
}

/// The member's rules, oldest first. Those the organization no longer allows are kept, since an
/// account's rules apply elsewhere too, but not in use here.
pub async fn rules(
    db: &impl Queries,
    actor: &Actor,
    asked: Option<Holder>,
) -> Result<Vec<Rule>, Error> {
    let (table, own) = rules_of(in_use(db, actor, asked).await?);
    let sql = format!(r#"SELECT {RULE} FROM "{table}" WHERE {own} ORDER BY "createdAt""#);
    let rows = db.rows(&sql, &[&actor.space_id, &actor.user_id]).await?;
    let mut rules: Vec<Rule> = rows.iter().map(Rule::read).collect::<Result<_, _>>()?;
    if rules.iter().any(|rule| rule.effect == ALWAYS_ALLOW)
        && !allows_for_good(db, &actor.space_id).await?
    {
        rules.retain(|rule| rule.effect != ALWAYS_ALLOW);
    }
    Ok(rules)
}

/// How much a member is asked before a bot acts.
#[derive(Clone, Copy)]
pub struct Review {
    pub enabled: bool,
    pub skip_approvals: bool,
}

impl Review {
    /// What holds until a member chooses: another model checks an action before it is asked about.
    const DEFAULT: Self = Self {
        enabled: true,
        skip_approvals: false,
    };
    const ASK: Self = Self {
        enabled: false,
        skip_approvals: false,
    };

    pub fn mode(self) -> &'static str {
        match self {
            Self {
                skip_approvals: true,
                ..
            } => "never",
            Self { enabled: true, .. } => "auto",
            _ => "ask",
        }
    }
}

/// What the member chose, or the default. Never being asked holds only while the organization
/// allows it.
pub async fn review(
    db: &impl Queries,
    actor: &Actor,
    asked: Option<Holder>,
) -> Result<Review, Error> {
    let (table, own) = match in_use(db, actor, asked).await? {
        Holder::Account => (
            "user_action_auto_review_preferences",
            r#"$1::text IS NOT NULL AND "userId" = $2"#,
        ),
        Holder::Space => (
            "action_auto_review_preferences",
            r#""spaceId" = $1 AND "userId" = $2"#,
        ),
    };
    let sql = format!(r#"SELECT "enabled", "skipApprovals" FROM "{table}" WHERE {own}"#);
    let row = db.first(&sql, &[&actor.space_id, &actor.user_id]).await?;
    let Some(row) = row else {
        return Ok(Review::DEFAULT);
    };
    let review = Review {
        enabled: row.try_get(0)?,
        skip_approvals: row.try_get(1)?,
    };
    if review.skip_approvals && !organization_allows(db, &actor.space_id, NEVER_ASK).await? {
        return Ok(Review::ASK);
    }
    Ok(review)
}

/// The rules and the mode of the copy in use, as they are at one moment.
pub async fn effective(db: &Scoped, actor: &Actor) -> Result<(Holder, Vec<Rule>, Review), Error> {
    let options = Options {
        isolation: Isolation::RepeatableRead,
        ..Options::default()
    };
    let tx = db.begin(options).await?;
    let holder = in_use(&tx, actor, None).await?;
    let rules = rules(&tx, actor, Some(holder)).await?;
    let review = review(&tx, actor, Some(holder)).await?;
    tx.commit().await?;
    Ok((holder, rules, review))
}

/// Saves a rule and drops any other for the same target in the same copy, so each target has one.
pub async fn save(
    db: &Scoped,
    contract: &Contract,
    actor: &Actor,
    (effect, kind, value): (&str, &str, &str),
    wanted: Wanted<'_>,
) -> Result<Rule, Error> {
    let tx = db.begin(Options::default()).await?;
    let given = Given {
        effect,
        kind,
        value,
        keeps_stricter: false,
    };
    let rule = given.save(&tx, contract, actor, wanted).await?;
    tx.commit().await?;
    Ok(rule)
}

/// A rule to save.
pub struct Given<'a> {
    pub effect: &'a str,
    pub kind: &'a str,
    pub value: &'a str,
    /// It leaves a rule for the same target that asks or refuses, and is refused itself.
    pub keeps_stricter: bool,
}

impl Given<'_> {
    pub async fn save(
        &self,
        tx: &Transaction,
        contract: &Contract,
        actor: &Actor,
        wanted: Wanted<'_>,
    ) -> Result<Rule, Error> {
        let Self { effect, kind, .. } = *self;
        let value = &*stored(self.value);
        let (space, user) = (&actor.space_id, &actor.user_id);
        if effect == ALWAYS_ALLOW {
            if kind == "tool" && !can_always_run(value) {
                let message = "This tool requires approval each time and cannot be always allowed.";
                return Err(ClientError::new(Kind::BadRequest, message).into());
            }
            if !allows_for_good(tx, space).await? {
                return Err(not_allowed("permanent approvals").into());
            }
        }
        let holder = wanted.hold(tx, actor).await?;
        let own_target = target(contract, kind, value);
        let owner = match holder {
            Holder::Account => format!("account:{user}"),
            Holder::Space => format!("{space}:{user}"),
        };
        let key = format!("approval-rule:{owner}:{kind}:{own_target}");
        lock(tx, &key).await?;

        let (table, own) = rules_of(holder);
        let sql = format!(r#"SELECT {RULE} FROM "{table}" WHERE {own} AND "matchKind" = $3"#);
        let rows = tx.rows(&sql, &[space, user, &kind]).await?;
        let (mut saved, mut replaced) = (None, Vec::new());
        for row in &rows {
            let rule = Rule::read(row)?;
            if rule.effect == effect && rule.value == value {
                saved = Some(rule);
            } else if target(contract, kind, &rule.value) == own_target {
                if self.keeps_stricter && rule.effect != ALWAYS_ALLOW {
                    let message = "Your approval settings ask about every site. Change that rule in settings to allow every site.";
                    return Err(ClientError::new(Kind::Conflict, message).into());
                }
                replaced.push(rule.id);
            }
        }
        let sql = format!(r#"DELETE FROM "{table}" WHERE "id" = ANY($1)"#);
        tx.execute(&sql, &[&replaced]).await?;
        if let Some(saved) = saved {
            return Ok(saved);
        }
        let (id, now) = (row_id::create()?, Timestamp::now());
        let sql = match holder {
            Holder::Account => {
                r#"INSERT INTO "user_action_approval_rules"
                    ("id", "userId", "effect", "matchKind", "matchValue", "createdAt")
                SELECT $1, $3, $4, $5, $6, $7 WHERE $2::text IS NOT NULL"#
            }
            Holder::Space => {
                r#"INSERT INTO "action_approval_rules"
                    ("id", "spaceId", "createdByUserId", "effect", "matchKind", "matchValue", "createdAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7)"#
            }
        };
        let params: [&dyn Param; 7] = [&id, space, user, &effect, &kind, &value, &now];
        tx.execute(sql, &params).await?;
        Ok(Rule {
            id,
            effect: effect.into(),
            kind: kind.into(),
            value: value.into(),
            created_at: now,
        })
    }
}

/// Saves what of the mode is given; the rest stays, or is the default at first.
pub async fn save_review(
    db: &Scoped,
    actor: &Actor,
    (enabled, skip_approvals): (Option<bool>, Option<bool>),
    wanted: Wanted<'_>,
) -> Result<(), Error> {
    let (space, user) = (&actor.space_id, &actor.user_id);
    let tx = db.begin(Options::default()).await?;
    if skip_approvals == Some(true) && !organization_allows(&tx, space, NEVER_ASK).await? {
        return Err(not_allowed("Never ask").into());
    }
    let (id, now) = (row_id::create()?, Timestamp::now());
    let sql = match wanted.hold(&tx, actor).await? {
        Holder::Account => {
            // Every Space that follows the account's copy waits for this.
            lock(&tx, &format!("approval-account:{user}")).await?;
            r#"INSERT INTO "user_action_auto_review_preferences" AS saved
                ("userId", "enabled", "skipApprovals", "createdAt", "updatedAt")
            SELECT $3, COALESCE($4, $6), COALESCE($5, $7), $8, $8
                WHERE $1::text IS NOT NULL AND $2::text IS NOT NULL
            ON CONFLICT ("userId") DO UPDATE SET "enabled" = COALESCE($4, saved."enabled"),
                "skipApprovals" = COALESCE($5, saved."skipApprovals"), "updatedAt" = $8"#
        }
        Holder::Space => {
            r#"INSERT INTO "action_auto_review_preferences" AS saved
                ("id", "spaceId", "userId", "enabled", "skipApprovals", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, COALESCE($4, $6), COALESCE($5, $7), $8, $8)
            ON CONFLICT ("spaceId", "userId") DO UPDATE SET "enabled" = COALESCE($4, saved."enabled"),
                "skipApprovals" = COALESCE($5, saved."skipApprovals"), "updatedAt" = $8"#
        }
    };
    let Review {
        enabled: on,
        skip_approvals: skip,
    } = Review::DEFAULT;
    let params: [&dyn Param; 8] = [
        &id,
        space,
        user,
        &enabled,
        &skip_approvals,
        &on,
        &skip,
        &now,
    ];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn remove(db: &Scoped, actor: &Actor, id: &str, wanted: Wanted<'_>) -> Result<(), Error> {
    let tx = db.begin(Options::default()).await?;
    let (table, own) = rules_of(wanted.hold(&tx, actor).await?);
    let sql = format!(r#"DELETE FROM "{table}" WHERE {own} AND "id" = $3"#);
    let removed = tx
        .execute(&sql, &[&actor.space_id, &actor.user_id, &id])
        .await?;
    if removed == 0 && wanted.expected.is_some() {
        return Err(changed().into());
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_rules_apart_by_what_they_are_about() {
        let contract = Contract::load().unwrap();
        let action = |name: &str, path: &str| {
            format!(r#"{ACTION}{{"connectionId":"c","path":"{path}","connectionName":"{name}"}}"#)
        };
        let of = |value: &str| target(&contract, "connection_tool", value);
        assert_eq!(of(&action("One", "a.B")), r#"["c","a.B"]"#);
        assert_eq!(of(&action("One", "a.B")), of(&action("Two", "a.B")));
        assert_ne!(of(&action("One", "a.B")), of(&action("One", "a.b")));
        assert_eq!(target(&contract, "tool", "Send_Mail"), "send_mail");
    }

    #[test]
    fn some_tools_are_asked_about_each_time() {
        for tool in ["place_call", " Skill_Delete ", "resume", "mcp__a__resume.2"] {
            assert!(!can_always_run(tool), "{tool}");
        }
        assert!(can_always_run("resume_download"));
    }
}
