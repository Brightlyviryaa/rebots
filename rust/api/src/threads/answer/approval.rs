//! What a person decided about an action a bot asked to take. Mirrors that part of
//! `commitAnswerRunInput` in `packages/db/src/threads/thread-ask.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::approvals::{changes, key::effect_key};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{json_text, length, parse_json};
use rakazo_core::sites::url_site;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::draft::{self, Edited};
use crate::approvals::{ACTION, ALWAYS_ALLOW, Given, Wanted, can_always_run};
use crate::mail::addresses::allow_in;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::StoredShape;
use crate::threads::blocks::present;

const ALLOW: &str = "allow";
const ALWAYS: &str = "always";
const DENY: &str = "deny";
/// Allows a fetch from every site for good.
const ANY_SITE: &str = "always_any_site";
/// What a rule about a site is for when it covers them all.
const EVERY_SITE: &str = "*";
const LONGEST_INSTRUCTIONS: usize = 20_000;

/// The site they send data to is in their arguments, so allowing one for good allows that site.
const FETCH: &str = "web_fetch";
const PAY: &str = "paid_request";
const SEND_MAIL: &str = "send_email";

const REQUEST: StoredShape<'static> = StoredShape {
    table: "external_effects",
    name: "request",
    shape: "",
};
const ACTIONS: StoredShape<'static> = StoredShape {
    table: "external_effects",
    name: "batchActions",
    shape: "approval/batch",
};

/// The run whose card is answered.
pub struct Asking<'a> {
    pub run: &'a str,
    pub bot: &'a str,
}

/// What the card's answer allows from now on.
enum Standing {
    Site(String),
    Tools(Vec<Value>),
}

pub struct Decision {
    /// The choice of the card that was made.
    pub choice: &'static str,
    /// The same as the audit log tells it, which knows every site from one.
    pub told: &'static str,
    pub effect: String,
    pub kind: String,
    /// The action as the person changed it, and its key where that depends on it.
    request: Option<Value>,
    key: Option<String>,
    instructions: Option<String>,
    values: Option<Value>,
    recipients: Option<Vec<String>>,
    standing: Option<Standing>,
}

/// The instructions a person wrote in place of the bot's.
fn instructions(answer: &str) -> Option<String> {
    let edited: Value = parse_json(answer).ok()?;
    let text = edited.at("instructions").as_str()?;
    let alone = edited.as_object()?.len() == 1;
    (alone && length(text) <= LONGEST_INSTRUCTIONS).then(|| text.to_owned())
}

/// The actions of a batch that can still be allowed for good, as they are now.
async fn lasting(tx: &Transaction, actions: Vec<Value>) -> Result<Vec<Value>, Error> {
    let mut lasting: Vec<Value> = actions
        .into_iter()
        .filter(|action| action.as_str().is_none_or(can_always_run))
        .collect();
    let of_server = |action: &Value| action.at("connectionId").as_str().map(str::to_owned);
    let Some(server) = lasting.iter().find_map(of_server) else {
        return Ok(lasting);
    };
    let sql = r#"SELECT "organizationId" IS NOT NULL FROM "mcp_servers" WHERE "id" = $1"#;
    let Some(row) = tx.first(sql, &[&server]).await? else {
        return Ok(Vec::new());
    };
    let revision = if row.try_get(0)? {
        // It stays the one that was allowed until the rule is saved.
        let sql = r#"SELECT "revision" FROM "mcp_servers" WHERE "id" = $1 FOR SHARE"#;
        let Some(row) = tx.first(sql, &[&server]).await? else {
            return Ok(Vec::new());
        };
        Value::from(row.try_get::<_, i32>(0)?)
    } else {
        Value::Undefined
    };
    lasting.retain(|action| {
        action.at("connectionId").as_str() == Some(&server)
            && action.at("connectionRevision") == &revision
    });
    Ok(lasting)
}

/// The kind and the value of the rule that is about a tool, or about one action of a connection.
fn rule(tool: &Value) -> (&'static str, String) {
    if let Some(name) = tool.as_str() {
        return ("tool", name.to_owned());
    }
    let parts = [
        "connectionId",
        "path",
        "connectionName",
        "connectionRevision",
    ];
    let action = present(parts.map(|part| (part, tool.at(part).clone())));
    let action = json_text(&Value::from(action));
    ("connection_tool", format!("{ACTION}{action}"))
}

impl Decision {
    /// Reads an answer to a card that asks for a permission. Nothing when it answers another
    /// question than the card's, or one that is settled.
    pub async fn read(
        call: &Call,
        tx: &Transaction,
        of: &Asking<'_>,
        card: &Value,
        answer: &str,
    ) -> Result<Option<Self>, Error> {
        let (update, shown) = (card.at("instructionUpdate"), card.at("outgoingDraft"));
        let mut choice = answer;
        let mut written = None;
        if update.is_truthy() && answer.starts_with('{') {
            let Some(text) = instructions(answer) else {
                return Ok(None);
            };
            written = Some(text);
            choice = ALLOW;
        }
        if shown.is_truthy() && answer != DENY {
            choice = ALLOW;
        }
        if choice == ANY_SITE && card.at("anySite").is_truthy() {
            choice = ALWAYS;
        }
        let mut choices = card.at("actions").as_array().unwrap_or_default().iter();
        let offered = choices.any(|action| action.at("id").as_str() == Some(choice));
        let known = [ALLOW, ALWAYS, DENY].into_iter().find(|id| *id == choice);
        let Some(mut choice) = known.filter(|_| offered) else {
            return Ok(None);
        };

        let effect = card.at("approvalEffectId").as_str().unwrap_or_default();
        let sql = r#"SELECT "kind", "request", "batchActions" FROM "external_effects"
            WHERE "id" = $1 AND "spaceId" = $2 AND "runId" = $3 AND "status" = 'intended'"#;
        let params: [&dyn Param; 3] = [&effect, &call.actor.space_id, &of.run];
        let Some(row) = tx.first(sql, &params).await? else {
            return Ok(None);
        };
        let kind: String = row.try_get(0)?;
        let request = Value::from(row.try_get::<_, serde_json::Value>(1)?);
        let contract = &call.services.contract;

        let mut edited = None;
        if shown.is_truthy() && choice == ALLOW {
            let draft = draft::edit(contract, &request, shown, answer);
            edited = draft.map_err(|draft::Unknown| REQUEST.refused(effect))?;
            if edited.is_none() {
                return Ok(None);
            }
        }
        let own = update.at("botId").as_str() == Some(of.bot);
        if update.is_truthy() && (kind != "update_bot" || !own || choice == ALWAYS) {
            return Ok(None);
        }
        let recipients = card.at("emailRecipients").as_array().map(|recipients| {
            let recipients = recipients.iter().filter_map(Value::as_str);
            recipients.map(str::to_owned).collect::<Vec<_>>()
        });
        let mut standing = None;
        if recipients.is_some() {
            if kind != SEND_MAIL {
                return Ok(None);
            }
        } else if matches!(answer, ALWAYS | ANY_SITE) {
            let batch: Option<serde_json::Value> = row.try_get(2)?;
            let batch = batch.map(Value::from).filter(|batch| *batch != Value::Null);
            let site = match kind.as_str() {
                FETCH if answer == ANY_SITE => Some(EVERY_SITE.to_owned()),
                PAY if answer == ANY_SITE => None,
                FETCH | PAY => request.at("url").as_str().and_then(url_site),
                _ => None,
            };
            standing = match site {
                Some(site) => Some(Standing::Site(site)),
                None if kind == FETCH => None,
                None => {
                    let actions = match batch {
                        None => vec![Value::from(kind.as_str())],
                        Some(batch) => {
                            let read = ACTIONS.read(&call.services, &batch);
                            if read.is_none() {
                                let message =
                                    "Skipping standing approval for invalid batch actions";
                                ACTIONS.report(&call.services, effect, message);
                            }
                            let read = read.as_ref().and_then(Value::as_array);
                            read.unwrap_or_default().to_vec()
                        }
                    };
                    let tools = lasting(tx, actions).await?;
                    (!tools.is_empty()).then_some(Standing::Tools(tools))
                }
            };
            // An older card can still allow the one action. The card then shows that.
            if standing.is_none() {
                choice = ALLOW;
            }
        }

        let (values, mut request) = match edited {
            Some(Edited { values, request }) => (Some(values), Some(request)),
            None => (None, written.as_ref().map(|_| request)),
        };
        let mut key = None;
        if let Some(text) = &written {
            // The action is made anew from what is stored, so it must be what it was.
            let Some(Value::Object(request)) = &mut request else {
                return Err(REQUEST.refused(effect).into());
            };
            request.insert("instructions", text.as_str());
            let arguments = serde_json::Value::from(Value::from(request.clone()));
            key = Some(effect_key(of.run, &kind, &arguments));
        }
        let told = match choice {
            ALWAYS if answer == ANY_SITE => ANY_SITE,
            choice => choice,
        };
        Ok(Some(Self {
            choice,
            told,
            effect: effect.to_owned(),
            kind,
            request,
            key,
            instructions: written,
            values,
            recipients,
            standing,
        }))
    }

    /// Lets the action go ahead or not, and keeps what holds from now on.
    pub async fn settle(
        &self,
        call: &Call,
        tx: &Transaction,
        of: &Asking<'_>,
    ) -> Result<(), Error> {
        let (status, recipients) = match self.choice {
            DENY => ("denied", None),
            _ => ("approved", self.recipients.as_ref()),
        };
        let sql = r#"UPDATE "external_effects" SET "status" = $2, "updatedAt" = $6,
                "approvedEmailRecipients" = COALESCE($3, "approvedEmailRecipients"),
                "request" = COALESCE($4, "request"), "idempotencyKey" = COALESCE($5, "idempotencyKey")
            WHERE "id" = $1 AND "status" = 'intended'"#;
        let request = self.request.clone().map(serde_json::Value::from);
        let now = Timestamp::now();
        let params: [&dyn Param; 6] = [
            &self.effect,
            &status,
            &recipients,
            &request,
            &self.key,
            &now,
        ];
        if tx.execute(sql, &params).await? != 1 {
            let message = "This request was already answered.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        if self.choice == ALWAYS
            && let Some(recipients) = &self.recipients
        {
            allow_in(call, tx, of.bot, recipients, true).await?;
        }
        let rules: Vec<(&str, String)> = match &self.standing {
            None => Vec::new(),
            Some(Standing::Site(site)) => vec![("site", site.clone())],
            Some(Standing::Tools(tools)) => tools.iter().map(rule).collect(),
        };
        for (kind, value) in rules {
            let given = Given {
                effect: ALWAYS_ALLOW,
                kind,
                value: &value,
                keeps_stricter: kind == "site" && value == EVERY_SITE,
            };
            let contract = &call.services.contract;
            given
                .save(tx, contract, &call.actor, Wanted::default())
                .await?;
        }
        Ok(())
    }

    /// Whether it changed whom the bot may write to.
    pub fn allows_recipients(&self) -> bool {
        self.kind == SEND_MAIL && self.told == ALWAYS
    }

    /// Has the card show what the person allowed instead of what the bot asked for.
    pub fn show(&self, asked: &Value, card: &mut Object) {
        if let (Some(values), Value::Object(draft)) = (&self.values, asked.at("outgoingDraft")) {
            let mut draft = draft.clone();
            draft.insert("values", values.clone());
            card.insert("outgoingDraft", draft);
        }
        if let (Some(after), Value::Object(update)) =
            (&self.instructions, asked.at("instructionUpdate"))
        {
            let before = update.get("before").and_then(Value::as_str);
            let detail = changes::shown(before.unwrap_or_default(), after);
            let mut update = update.clone();
            update.insert("after", after.as_str());
            card.insert("instructionUpdate", update);
            card.insert("detail", detail);
        }
    }
}
