//! Routines a person names in a message, which run now. Mirrors the `sendWithRoutines` procedure in
//! `apps/api/src/routes/threads.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::Param;

use super::{Given, Post, send};
use crate::routes::given;
use crate::routines::press::{Instructions, Target as Routine, record};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs;
use crate::threads::blocks::present;

struct Entry {
    routine: Routine,
    instructions: Instructions,
    /// What the run is found by when the message is sent again.
    nonce: String,
}

pub struct Named {
    entries: Vec<Entry>,
    nonces: Vec<String>,
}

impl Named {
    /// The routines, for a member who may run them.
    async fn read(call: &Call, input: &Value) -> Result<Self, Error> {
        let mut ids: Vec<&str> = Vec::new();
        for id in input.at("routineIds").as_array().unwrap_or_default() {
            let id = id.as_str().unwrap_or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let mut routines = Vec::with_capacity(ids.len());
        for id in ids {
            routines.push(Routine::in_own_chat(call, id).await?);
        }
        let (user, key) = (&call.actor.user_id, given(input, "clientNonce"));
        let mut entries = Vec::with_capacity(routines.len());
        for routine in routines {
            let id = &routine.routine.id;
            entries.push(Entry {
                nonce: format!("routine-run:{user}:routine-mention:{key}:{id}"),
                instructions: Instructions::of(call, &routine).await?,
                routine,
            });
        }
        let nonces = entries.iter().map(|entry| entry.nonce.clone()).collect();
        Ok(Self { entries, nonces })
    }

    /// The runs this message started.
    async fn started(&self, call: &Call, db: &impl Queries) -> Result<Vec<String>, Error> {
        let sql = r#"SELECT "id" FROM "runs" WHERE "spaceId" = $1 AND "userId" = $2 AND "clientNonce" = ANY($3)
            ORDER BY "createdAt", "id""#;
        let actor = &call.actor;
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &self.nonces];
        let rows = db.rows(sql, &params).await?;
        let runs = rows.iter().map(|row| row.try_get(0));
        Ok(runs.collect::<Result<_, _>>()?)
    }

    /// Records a run of each. Nothing where one is there: the message was taken before, and what
    /// it started then is all it starts.
    async fn record(&self, call: &Call, tx: &Transaction) -> Result<Option<Vec<String>>, Error> {
        if !self.started(call, tx).await?.is_empty() {
            return Ok(None);
        }
        let mut runs = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let nonce = Some(&entry.nonce);
            let run = record(tx, call, &entry.routine, &entry.instructions, nonce).await?;
            runs.push(run.id);
        }
        Ok(Some(runs))
    }

    /// Starts them without a message: all or none.
    async fn run(&self, call: &Call) -> Result<(), Error> {
        let attempt = async || {
            let tx = call.db.begin(Options::default()).await?;
            let runs = self.record(call, &tx).await?;
            if runs.is_some() {
                tx.commit().await?;
            }
            Ok::<_, Error>(runs.unwrap_or_default())
        };
        for run in retry_conflicts(attempt).await? {
            runs::wake(call, &run).await;
        }
        Ok(())
    }
}

impl Post<'_> {
    /// Records the routines that go with the message, unless they ran for it before.
    pub async fn record_routines(&self) -> Result<Option<Vec<String>>, Error> {
        match self.routines {
            Some(routines) => routines.record(self.call, self.tx).await,
            None => Ok(Some(Vec::new())),
        }
    }
}

/// Sends the message and starts the routines it names, once for its nonce. Without words or files
/// only the routines run.
pub async fn send_with(call: &Call, input: &Value) -> Result<Value, Error> {
    let routines = Named::read(call, input).await?;
    let message = Given::read(call, input);
    let attempt = async {
        if !message.says_something() {
            return routines.run(call).await.map(|()| None);
        }
        send(call, input, &message, Some(&routines)).await
    };
    let sent = match attempt.await {
        Ok(sent) => sent,
        // The same message at once may have started them.
        Err(error) if error.is_unique_violation() => {
            match routines.started(call, &call.db).await?.is_empty() {
                true => return Err(error),
                false => None,
            }
        }
        Err(error) => return Err(error),
    };
    let runs = routines.started(call, &call.db).await?;
    let runs = runs.into_iter().map(Value::from).collect::<Vec<_>>();
    let shown = present([
        ("routineRunIds", runs.into()),
        ("send", sent.map_or(Value::Undefined, Value::from)),
    ]);
    Ok(shown.into())
}
