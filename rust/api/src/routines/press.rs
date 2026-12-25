//! Runs a routine when a member asks for it. Mirrors `runNow` of `apps/api/src/routes/routines.ts` and
//! what it uses of `apps/api/src/routines/routines.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::prefix;
use rakazo_core::skills::{self, Playbook};
use rakazo_db::columns::Columns;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::TASK;
use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::Param;

use super::from_page::{self, Asked};
use super::{Owner, Routine};
use crate::bots::chat_moved;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, Queued};
use crate::skills::usable;
use crate::threads::locking;

/// A routine and the chat it runs in.
pub struct Target {
    pub routine: Routine,
    pub bot: String,
    pub thread: String,
}

impl Target {
    /// The routine for a member who may use its bot. It runs in the chat its schedule would use, so
    /// one that was made in a group runs there.
    pub async fn of(call: &Call, id: &str) -> Result<Self, Error> {
        let routine = Routine::find(call, id, "").await?.ok_or(Error::Missing)?;
        let bot = Owner::get(call, &routine.bot_id).await?;
        // A member's private routine only runs in their own chat with a private bot.
        if routine.member_user_id.is_some() && !bot.private {
            return Err(Error::Missing);
        }
        let own = bot.thread.ok_or(Error::Missing)?;
        let group = match &routine.thread_id {
            Some(thread) if !thread.is_empty() => {
                let sql = r#"SELECT 1 FROM "threads" AS thread WHERE thread."id" = $1 AND thread."spaceId" = $2
                    AND ((NOT $4 AND thread."botId" = $3) OR EXISTS (SELECT 1 FROM "chat_groups" AS chat
                        JOIN "chat_group_members" AS member ON member."groupId" = chat."id" AND member."botId" = $3
                        WHERE chat."id" = thread."groupId" AND chat."archivedAt" IS NULL))"#;
                let params: [&dyn Param; 4] = [thread, &routine.space_id, &bot.id, &bot.private];
                let is_there = call.db.first(sql, &params).await?.is_some();
                is_there.then(|| thread.clone())
            }
            _ => None,
        };
        Ok(Self {
            routine,
            bot: bot.id,
            thread: group.unwrap_or(own),
        })
    }
}

/// What a run by hand is told.
pub struct Instructions {
    pub prompt: String,
    /// Whether no plugin of the member's own added to it.
    plugin_free: bool,
}

impl Instructions {
    /// The routine's prompt with the skills it names written in.
    pub async fn of(call: &Call, target: &Target) -> Result<Self, Error> {
        let (skills, original) = (usable(&call.db, &call.actor).await?, &target.routine.prompt);
        let expanded = |with_plugins: bool| {
            let skills = skills.iter();
            let skills = skills.filter(|skill| with_plugins || !skill.is_personal_plugin());
            let skills: Vec<_> = skills
                .map(|skill| skills::Skill {
                    name: &skill.name,
                    content: &skill.content,
                })
                .collect();
            skills::expand(original, &skills)
        };
        let mut prompt = expanded(true);
        let plugin_free = prompt == *original || prompt == expanded(false);
        if let Some(taught) = taught(call, target).await? {
            prompt = format!("{taught}\n\n{prompt}");
        }
        Ok(Self {
            prompt,
            plugin_free,
        })
    }
}

/// What the skill that the member taught the bot says, when the routine asks for one.
async fn taught(call: &Call, target: &Target) -> Result<Option<String>, Error> {
    let sql = r#"SELECT skill."name", skill."goal", skill."playbook" FROM "taught_skills" AS skill
        WHERE skill."spaceId" = $1 AND skill."botId" = $2 AND skill."userId" = $3 AND skill."status" = 'saved'
            AND (skill."memberUserId" IS NULL OR (skill."memberUserId" = $3 AND EXISTS (SELECT 1 FROM "threads"
                WHERE "id" = $4 AND "spaceId" = skill."spaceId" AND "memberUserId" = $3)))
        ORDER BY skill."id""#;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let params: [&dyn Param; 4] = [space, &target.bot, user, &target.thread];
    for row in call.db.rows(sql, &params).await? {
        let (name, goal): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let is_named = !name.is_empty();
        if !skills::invokes(&target.routine.prompt, if is_named { &name } else { &goal }) {
            continue;
        }
        let playbook: serde_json::Value = row.try_get(2)?;
        let name = if is_named { &name } else { prefix(&goal, 80) };
        return Ok(Some(skills::run_prompt(name, &Playbook::read(&playbook))));
    }
    Ok(None)
}

/// A run, and the group it went to where that is not the bot's own chat.
struct Run {
    id: String,
    group: Option<String>,
}

impl Run {
    fn shown(self) -> Value {
        let shown = [
            ("runId", Value::from(self.id)),
            ("groupId", self.group.into()),
        ];
        Object::from_iter(shown).into()
    }
}

/// A model that was chosen for the routine, which its runs then use.
struct Pin {
    provider: String,
    model: String,
    thinking: Option<String>,
}

impl Pin {
    fn of(
        provider: Option<String>,
        model: Option<String>,
        thinking: Option<String>,
    ) -> Option<Self> {
        let given = |text: Option<String>| text.filter(|text| !text.is_empty());
        Some(Self {
            provider: given(provider)?,
            model: given(model)?,
            thinking,
        })
    }
}

/// The run that this request already started. Only one run in a Space has the key, and it is found
/// whatever chat it went to, so that asking again finds it after its group is gone.
async fn started(
    db: &impl Queries,
    call: &Call,
    routine: &str,
    nonce: Option<&String>,
) -> Result<Option<Run>, Error> {
    let Some(nonce) = nonce else {
        return Ok(None);
    };
    let sql = r#"SELECT run."id", thread."groupId" FROM "runs" AS run
        JOIN "threads" AS thread ON thread."id" = run."threadId"
        WHERE run."spaceId" = $1 AND run."userId" = $2 AND run."routineId" = $3 AND run."clientNonce" = $4
        LIMIT 1"#;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let row = db.first(sql, &[space, user, &routine, nonce]).await?;
    row.map(|row| {
        Ok(Run {
            id: row.try_get(0)?,
            group: row.try_get(1)?,
        })
    })
    .transpose()
}

/// The run that the member's earlier press is still working on, which pressing again returns. One
/// with other instructions, or another model set for the routine since, is another run. Presses at
/// once wait for each other.
async fn working(
    tx: &Transaction,
    call: &Call,
    target: &Target,
    prompt: &str,
) -> Result<Option<Run>, Error> {
    let Target {
        routine, thread, ..
    } = target;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let lock = "SELECT pg_advisory_xact_lock(hashtext('routine-run-now'), hashtext($1))";
    tx.execute(lock, &[&format!("{}:{user}", routine.id)])
        .await?;
    let pin = Pin::of(
        routine.provider.clone(),
        routine.model.clone(),
        routine.thinking.clone(),
    );
    let mut params: Vec<&dyn Param> = vec![space, user, &routine.id, thread];
    let mut pinned = r#"NOT run."modelPinned""#;
    if let Some(pin) = &pin {
        // A backup model that takes over replaces the run's, while the routine stays as it was.
        pinned = r#"run."modelPinned" AND run."thinkingLevel" IS NOT DISTINCT FROM $5
            AND ((run."modelProvider" = $6 AND run."modelId" = $7) OR run."createdAt" >= $8)"#;
        let further: [&dyn Param; 4] = [&pin.thinking, &pin.provider, &pin.model, &routine.updated];
        params.extend(further);
    }
    // Only a run by hand has the snapshot, so a scheduled one never stands in for a press.
    let sql = format!(
        r#"SELECT run."id", thread."groupId", task."id", task."threadId", task."spaceId", task."prompt"
        FROM "runs" AS run JOIN "threads" AS thread ON thread."id" = run."threadId"
        JOIN "tasks" AS task ON task."id" = run."taskId"
        WHERE run."spaceId" = $1 AND run."userId" = $2 AND run."routineId" = $3 AND run."threadId" = $4
            AND run."status" IN ('queued', 'leased', 'running') AND task."routinePromptSnapshot" AND {pinned}
        ORDER BY run."createdAt" DESC"#
    );
    for row in tx.rows(&sql, &params).await? {
        let (id, owner): (String, String) = (row.try_get(2)?, row.try_get(3)?);
        let space: String = row.try_get(4)?;
        let at = RowRef {
            id: &id,
            owner: &owner,
            space_id: Some(&space),
        };
        // Prompts are stored encrypted, so they can only be compared once they are read.
        let vault = call.services.db.vault();
        let told = vault.open_text(&TASK, &at, "prompt", row.try_get(5)?);
        if told.await? == prompt {
            return Ok(Some(Run {
                id: row.try_get(0)?,
                group: row.try_get(1)?,
            }));
        }
    }
    Ok(None)
}

/// Records a run by hand, with its instructions as they are now.
async fn record(
    tx: &Transaction,
    call: &Call,
    target: &Target,
    instructions: &Instructions,
    nonce: Option<&String>,
) -> Result<Run, Error> {
    let Target {
        routine,
        bot,
        thread,
    } = target;
    let queued = Queued {
        bot,
        thread,
        user: &call.actor.user_id,
        trigger: "routine",
    };
    let mut more = Columns::default();
    more.set("routinePromptRaw", instructions.plugin_free);
    more.set("routinePromptSnapshot", true);
    let prompt = instructions.prompt.clone();
    let task = queued.task(call, tx, prompt, &more).await?;
    // The bot may have switched chats since it was read. The new task keeps it from doing so now.
    let sql = r#"SELECT thread."groupId", COALESCE(bot."conversationMode" = 'private', false)
                OR COALESCE(own."conversationMode" <> 'private', false)
        FROM "threads" AS thread LEFT JOIN "bots" AS bot ON bot."id" = thread."botId"
        LEFT JOIN "bots" AS own ON own."id" = thread."memberBotId" WHERE thread."id" = $1"#;
    let row = tx.first(sql, &[thread]).await?.ok_or(Error::Missing)?;
    if row.try_get(1)? {
        return Err(chat_moved());
    }
    let sql =
        r#"SELECT "modelProvider", "modelId", "thinkingLevel" FROM "routines" WHERE "id" = $1"#;
    let model = tx.first(sql, &[&routine.id]).await?.ok_or(Error::Missing)?;
    let mut more = Columns::default();
    more.set("routineId", routine.id.clone());
    if let Some(pin) = Pin::of(model.try_get(0)?, model.try_get(1)?, model.try_get(2)?) {
        more.set("modelProvider", pin.provider);
        more.set("modelId", pin.model);
        more.set("thinkingLevel", pin.thinking);
        more.set("modelPinned", true);
    }
    more.set_given("clientNonce", nonce.cloned());
    Ok(Run {
        id: queued.run(call, tx, &task, &more).await?,
        group: row.try_get(0)?,
    })
}

/// Starts the run, or finds the one that is meant.
async fn start(
    call: &Call,
    target: &Target,
    instructions: &Instructions,
    nonce: Option<&String>,
    page: Option<&Asked<'_>>,
) -> Result<Run, Error> {
    let options = page.map_or_else(Options::default, |_| locking());
    let tx = call.db.begin(options).await?;
    if let Some(run) = started(&tx, call, &target.routine.id, nonce).await? {
        return Ok(run);
    }
    if let Some(page) = page {
        from_page::lock(&tx, call, page, target, &instructions.prompt).await?;
    } else if nonce.is_none()
        // A request with a key has to find its own run later, so it never takes another one.
        && let Some(run) = working(&tx, call, target, &instructions.prompt).await?
    {
        return Ok(run);
    }
    let run = record(&tx, call, target, instructions, nonce).await?;
    tx.commit().await?;
    Ok(run)
}

/// Runs a routine now. A key makes a request that is repeated find the run it started.
pub async fn run(
    call: &Call,
    routine: &str,
    key: Option<&str>,
    page: Option<Asked<'_>>,
) -> Result<Value, Error> {
    let key = key.filter(|key| !key.is_empty());
    // With the member's id in it, nobody else ever takes the key.
    let nonce = key.map(|key| format!("routine-run:{}:{key}", call.actor.user_id));
    let nonce = nonce.as_ref();
    // First of all, so that asking again finds no run of a bot the member lost. A page that was
    // published again since does not hide the run it started.
    let target = match &page {
        Some(page) => from_page::target(call, page, true).await?,
        None => Target::of(call, routine).await?,
    };
    if let Some(run) = started(&call.db, call, &target.routine.id, nonce).await? {
        return Ok(run.shown());
    }
    let instructions = Instructions::of(call, &target).await?;
    let begun = || start(call, &target, &instructions, nonce, page.as_ref());
    let run = match retry_conflicts(begun).await {
        Ok(run) => run,
        // The same request at once may have started it.
        Err(error) => {
            let run = started(&call.db, call, &target.routine.id, nonce).await?;
            return run.map(Run::shown).ok_or(error);
        }
    };
    runs::wake(call, &run.id).await;
    Ok(run.shown())
}
