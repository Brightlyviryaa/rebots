//! Routines as a member of the Space sees them. Mirrors `apps/api/src/routines/routines.ts`.

use std::collections::{HashMap, HashSet};

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use rakazo_core::names::is_readable;
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use super::events::{self, Events, FILTERS};
use super::{COMPUTER, Routine, has_computer};
use crate::models::catalog::canonical;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How late a run may be before its schedule counts as delayed.
const GRACE_MS: i64 = 5 * 60_000;

fn shown(call: &Call, routine: &Routine) -> Object {
    let moment = |at: Option<Timestamp>| Value::from(at.map(Timestamp::iso));
    let filters = FILTERS.read(&call.services, &routine.id, &routine.filters);
    let filters = filters.unwrap_or_else(|| Object::new().into());
    let senders = events::senders(routine.senders.as_deref());
    let events = Events {
        webhook: routine.webhook,
        git: routine.git,
        chat: routine.chat.clone(),
        senders: senders.map(str::to_owned),
        filters: filters.clone(),
    };
    let subscriptions = events.subscriptions(events::stored_of_space(call, routine));
    let provider = routine.provider.as_deref().filter(|own| !own.is_empty());
    let late = |at: Timestamp| Timestamp::now().0 - at.0 > GRACE_MS;
    let is_late = routine.active && routine.next_run.is_some_and(late);
    let crons = routine.crons.iter().map(|cron| Value::from(cron.as_str()));
    [
        ("id", Value::from(routine.id.as_str())),
        ("botId", routine.bot_id.as_str().into()),
        ("name", routine.name.as_str().into()),
        ("prompt", routine.prompt.as_str().into()),
        ("crons", crons.collect::<Vec<_>>().into()),
        ("timezone", routine.timezone.as_str().into()),
        ("active", routine.active.into()),
        ("notify", routine.notify.into()),
        ("inChat", routine.in_chat.into()),
        ("sendToMessagingApp", routine.to_messaging_app.into()),
        ("rememberItems", routine.remembers.into()),
        ("webhookEnabled", routine.webhook.into()),
        ("githubEnabled", routine.git.into()),
        ("messageProvider", routine.chat.clone().into()),
        ("emailSenders", senders.into()),
        ("eventFilters", filters),
        ("subscriptions", subscriptions),
        ("modelProvider", provider.map(canonical).into()),
        ("modelId", routine.model.clone().into()),
        ("thinkingLevel", routine.thinking.clone().into()),
        ("watch", events::watch(call, routine).unwrap_or(Value::Null)),
        (
            "watchState",
            events::watched(call, routine).unwrap_or(Value::Null),
        ),
        ("lastRunAt", moment(routine.last_run)),
        ("nextRunAt", moment(routine.next_run)),
        ("endsAt", moment(routine.ends)),
        ("scheduleDelayed", is_late.into()),
        ("createdAt", routine.created.iso().into()),
    ]
    .into_iter()
    .collect()
}

/// Which routines the viewer may let use their own computer, and which of them do now.
async fn computers(
    call: &Call,
    routines: &[Routine],
    owners: &HashMap<String, String>,
) -> Result<HashMap<String, bool>, Error> {
    let viewer = &call.actor.user_id;
    let is_own = |routine: &&Routine| {
        routine.user_id == *viewer && owners.get(&routine.bot_id) == Some(viewer)
    };
    let own: Vec<&Routine> = routines.iter().filter(is_own).collect();
    if own.is_empty() || !has_computer(call, viewer).await? {
        return Ok(HashMap::new());
    }
    let bots: Vec<String> = own.iter().map(|routine| routine.bot_id.clone()).collect();
    let threads = own.iter().filter_map(|routine| routine.thread_id.clone());
    let threads: Vec<String> = threads.collect();
    let sql = r#"SELECT "id" FROM "bots" WHERE "id" = ANY($1) AND $3 = ANY("disabledBuiltinTools")
        UNION ALL SELECT "id" FROM "threads" WHERE "id" = ANY($2) AND "groupId" IS NOT NULL"#;
    let rows = call.db.rows(sql, &[&bots, &threads, &COMPUTER]).await?;
    let ids = rows.iter().map(|row| row.try_get(0));
    let refused: HashSet<String> = ids.collect::<Result<_, _>>()?;
    let may = own.into_iter().filter(|routine| {
        let thread = routine.thread_id.as_ref();
        !refused.contains(&routine.bot_id) && !thread.is_some_and(|id| refused.contains(id))
    });
    let uses = may.map(|routine| {
        let approved = routine.computer_prompt.as_deref();
        let uses = approved == Some(digest(&routine.prompt).as_str());
        (routine.id.clone(), uses)
    });
    Ok(uses.collect())
}

/// The names the Space's members go by. One that holds its account's address stays hidden.
async fn names(call: &Call, routines: &[Routine]) -> Result<HashMap<String, String>, Error> {
    let users: HashSet<&str> = routines.iter().map(|one| one.user_id.as_str()).collect();
    let users: Vec<String> = users.into_iter().map(str::to_owned).collect();
    let sql = r#"SELECT person."id", person."name", person."email" FROM "space_members" AS placed
        JOIN "user" AS person ON person."id" = placed."userId"
        WHERE placed."spaceId" = $1 AND placed."userId" = ANY($2)"#;
    let rows = call.db.rows(sql, &[&call.actor.space_id, &users]).await?;
    let names = rows.iter().map(|row| {
        let (name, email): (String, String) = (row.try_get(1)?, row.try_get(2)?);
        let tells = name.to_lowercase().contains(&email.to_lowercase());
        let name = (!tells).then(|| trim(&name));
        let name = match name {
            Some(name) if is_readable(name)? => name,
            _ => "Member",
        };
        Ok((row.try_get(0)?, name.to_owned()))
    });
    names.collect()
}

/// The routines, each with whose accounts it runs with. `owners` says who made each of their bots.
pub async fn all(
    call: &Call,
    routines: &[Routine],
    owners: &HashMap<String, String>,
) -> Result<Vec<Object>, Error> {
    if routines.is_empty() {
        return Ok(Vec::new());
    }
    let viewer = &call.actor.user_id;
    let computers = computers(call, routines, owners).await?;
    let names = names(call, routines).await?;
    let views = routines.iter().map(|routine| {
        let is_own = routine.user_id == *viewer;
        let mut view = shown(call, routine);
        view.insert("editable", is_own);
        if let Some(owner) = owners.get(&routine.bot_id) {
            view.insert("canUseInboundTriggers", owner == viewer);
        }
        let runs_as = names.get(&routine.user_id).map(|name| {
            let name = [("name", Value::from(name.as_str()))].into_iter();
            Value::from(Object::from_iter(name.chain([("isViewer", is_own.into())])))
        });
        view.insert("runsAs", runs_as.unwrap_or(Value::Null));
        if let Some(uses) = computers.get(&routine.id) {
            view.insert("useComputer", *uses);
        }
        view
    });
    Ok(views.collect())
}

pub async fn one(call: &Call, routine: Routine, owner: &str) -> Result<Value, Error> {
    let owners = HashMap::from([(routine.bot_id.clone(), owner.to_owned())]);
    let views = all(call, &[routine], &owners).await?;
    views
        .into_iter()
        .next()
        .map(Value::from)
        .ok_or(Error::Missing)
}
