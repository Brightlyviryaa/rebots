//! Emails by the conversation they belong to.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::Kind;
use rakazo_core::js::{compare, one_line, prefix, trim};
use rakazo_db::content::search::Domain;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::labels::label;
use super::messages::{COLUMNS, Message, Part};
use super::{mailboxes, refused, require_owned};
use crate::rpc::Call;
use crate::rpc::error::Error;

const LIMIT: i32 = 50;
/// How many emails a search reads, newest first.
const SCANNED: i32 = 500;
const SNIPPET: usize = 160;

/// Which threads are listed.
pub struct Wanted<'a> {
    /// One bot's, or every one of the person's own.
    pub mailbox: Option<&'a str>,
    pub folder: &'a str,
    /// Those with a label, in any folder.
    pub label: Option<&'a str>,
    pub search: Option<&'a str>,
    pub limit: Option<i32>,
}

/// Threads by their bot and id, those written to last first.
struct Found {
    bots: Vec<String>,
    threads: Vec<String>,
}

impl Wanted<'_> {
    /// The newest threads of the folder, or with the label.
    async fn newest(&self, call: &Call, bots: &[String], limit: i32) -> Result<Found, Error> {
        let holds = match self.folder {
            _ if self.label.is_some() => {
                r#"bool_or(EXISTS (SELECT 1 FROM "bot_email_message_labels" WHERE "messageId" = m."id" AND "labelId" = $3))"#
            }
            "sent" => r#"bool_or(m."sent")"#,
            "archived" => r#"bool_and(m."archivedAt" IS NOT NULL)"#,
            "unread" => {
                r#"bool_or(NOT m."sent" AND m."readAt" IS NULL AND m."archivedAt" IS NULL)"#
            }
            _ => r#"bool_or(NOT m."sent" AND m."archivedAt" IS NULL)"#,
        };
        let sql = format!(
            r#"SELECT m."botId", coalesce(m."threadId", m."id") FROM "bot_email_messages" AS m
                WHERE m."spaceId" = $1 AND m."botId" = ANY($2)
                GROUP BY m."botId", coalesce(m."threadId", m."id")
                HAVING {holds} AND ($3::text IS NULL OR true) ORDER BY max(m."receivedAt") DESC LIMIT $4"#
        );
        let params: [&dyn Param; 4] = [&call.actor.space_id, &bots, &self.label, &i64::from(limit)];
        let rows = call.db.rows(&sql, &params).await?;
        let part = |index: usize| rows.iter().map(move |row| row.try_get(index));
        Ok(Found {
            bots: part(0).collect::<Result<_, _>>()?,
            threads: part(1).collect::<Result<_, _>>()?,
        })
    }
}

/// The threads of the newest emails that say the query.
async fn search(call: &Call, bots: &[String], query: &str) -> Result<Found, Error> {
    let vault = call.services.db.vault();
    let space = &call.actor.space_id;
    let lists = vault.search_tokens(space, query, Domain::Prefix).await?;
    // Nothing of a Space without keys was ever sealed, and there the database finds them all.
    let sealed = !lists.is_empty();
    let lists: Vec<_> = lists.into_iter().filter(|list| !list.is_empty()).collect();
    let any = sealed && lists.is_empty();
    let like = format!("%{query}%");
    let scanned = i64::from(SCANNED);
    let mut params: Vec<&dyn Param> = vec![space, &bots, &any, &like, &scanned];
    let mut holds = String::new();
    for list in &lists {
        params.push(list);
        holds += &format!(r#" OR m."searchTokens" @> ${}"#, params.len());
    }
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "bot_email_messages" AS m WHERE m."spaceId" = $1 AND m."botId" = ANY($2)
            AND ($3 OR m."fromAddress" ILIKE $4 OR m."fromName" ILIKE $4 OR m."subject" ILIKE $4
                OR m."text" ILIKE $4{holds})
        ORDER BY m."receivedAt" DESC, m."id" LIMIT $5"#
    );
    let (mut found, mut known) = (Vec::new(), HashSet::new());
    let query = trim(query).to_lowercase();
    for row in call.db.rows(&sql, &params).await? {
        let message = Message::read(row)?;
        if sealed && !says(call, &message, &query).await? {
            continue;
        }
        let key = (message.mailbox, message.thread);
        if known.insert(key.clone()) {
            found.push(key);
        }
    }
    let (bots, threads) = found.into_iter().unzip();
    Ok(Found { bots, threads })
}

async fn says(call: &Call, message: &Message, query: &str) -> Result<bool, Error> {
    for part in [Part::Address, Part::Name, Part::Subject, Part::Text] {
        let text = message.open(call, part).await?;
        if text.to_lowercase().contains(query) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn at(shown: Option<Timestamp>) -> Value {
    shown.map(|at| at.iso()).into()
}

/// A thread's emails, oldest first.
struct Thread(Vec<Message>);

impl Thread {
    fn has(&self, fits: impl Fn(&Message) -> bool) -> bool {
        self.0.iter().any(fits)
    }

    fn unread(&self) -> bool {
        self.has(|email| !email.sent && email.read_at.is_none() && email.archived_at.is_none())
    }

    fn archived(&self) -> bool {
        self.0.iter().all(|email| email.archived_at.is_some())
    }

    fn labels(&self) -> Vec<Value> {
        let mut known = HashSet::new();
        let labels = self.0.iter().flat_map(|email| &email.labels);
        let labels = labels.filter(|label| known.insert(label.as_str()));
        labels.map(|label| label.as_str().into()).collect()
    }

    fn fits(&self, wanted: &Wanted<'_>) -> bool {
        if let Some(label) = wanted.label {
            return self.has(|email| email.labels.iter().any(|held| held == label));
        }
        match wanted.folder {
            "sent" => self.has(|email| email.sent),
            "archived" => self.archived(),
            "unread" => self.unread(),
            _ => self.has(|email| !email.sent && email.archived_at.is_none()),
        }
    }

    async fn shown(&self, call: &Call) -> Result<Value, Error> {
        let (Some(first), Some(last)) = (self.0.first(), self.0.last()) else {
            return Err(Error::Missing);
        };
        let (mut participants, mut files): (Vec<String>, _) = (Vec::new(), false);
        for email in &self.0 {
            let mut name = email.open(call, Part::Name).await?;
            if name.is_empty() {
                name = email.open(call, Part::Address).await?;
            }
            if !name.is_empty() && !participants.contains(&name) {
                participants.push(name);
            }
            files = files || !email.files(call)?.is_empty();
        }
        let mut subject = first.open(call, Part::Subject).await?;
        if subject.is_empty() {
            subject = last.open(call, Part::Subject).await?;
        }
        let text = last.open(call, Part::Text).await?;
        let participants: Vec<Value> = participants.into_iter().map(Value::from).collect();
        #[allow(clippy::cast_precision_loss)]
        let count = self.0.len() as f64;
        let shown = Object::from_iter([
            ("id", Value::from(first.thread.as_str())),
            ("mailboxId", first.mailbox.as_str().into()),
            ("subject", subject.into()),
            ("snippet", one_line(prefix(&text, SNIPPET)).into()),
            ("fromAddress", last.open(call, Part::Address).await?.into()),
            ("fromName", last.open(call, Part::Name).await?.into()),
            ("participants", participants.into()),
            ("lastMessageId", last.id.as_str().into()),
            ("lastMessageAt", last.received_at.iso().into()),
            ("messageCount", count.into()),
            ("unread", self.unread().into()),
            ("archived", self.archived().into()),
            ("hasSent", self.has(|email| email.sent).into()),
            ("hasAttachments", files.into()),
            ("labelIds", self.labels().into()),
        ]);
        Ok(shown.into())
    }
}

/// Where a thread's emails are: `m` rows of the thread `$3` of the bot `$2` in the Space `$1`.
pub const OF_THREAD: &str = r#"m."spaceId" = $1 AND m."botId" = $2
    AND (m."threadId" = $3 OR (m."id" = $3 AND m."threadId" IS NULL))"#;

pub async fn list(call: &Call, wanted: &Wanted<'_>) -> Result<Vec<Value>, Error> {
    let bots = match wanted.mailbox {
        Some(mailbox) => {
            require_owned(call, mailbox).await?;
            vec![mailbox.to_owned()]
        }
        None => {
            let boxes = mailboxes(call).await?;
            let ids = boxes.iter().filter_map(|held| held.get("id"));
            ids.filter_map(Value::as_str).map(str::to_owned).collect()
        }
    };
    if bots.is_empty() {
        return Ok(Vec::new());
    }
    let limit = wanted.limit.unwrap_or(LIMIT);
    let query = wanted.search.map(trim).filter(|query| !query.is_empty());
    let found = match query {
        Some(query) => search(call, &bots, query).await?,
        None => wanted.newest(call, &bots, limit).await?,
    };
    if found.threads.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        r#"SELECT {COLUMNS} FROM unnest($2::text[], $3::text[]) AS wanted("bot", "thread")
            JOIN "bot_email_messages" AS m ON m."botId" = wanted."bot"
                AND (m."threadId" = wanted."thread" OR (m."id" = wanted."thread" AND m."threadId" IS NULL))
            WHERE m."spaceId" = $1 ORDER BY m."receivedAt", m."id""#
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &found.bots, &found.threads];
    let mut threads: HashMap<(String, String), Thread> = HashMap::new();
    for row in call.db.rows(&sql, &params).await? {
        let email = Message::read(row)?;
        let key = (email.mailbox.clone(), email.thread.clone());
        threads
            .entry(key)
            .or_insert_with(|| Thread(Vec::new()))
            .0
            .push(email);
    }
    let mut threads: Vec<Thread> = threads.into_values().collect();
    for thread in &mut threads {
        thread.0.sort_by(|one, two| {
            let earlier = one.received_at.0.cmp(&two.received_at.0);
            earlier.then_with(|| compare(&one.id, &two.id))
        });
    }
    threads.retain(|thread| thread.fits(wanted));
    threads.sort_by(newest_first);
    threads.truncate(usize::try_from(limit).unwrap_or_default());
    let mut shown = Vec::with_capacity(threads.len());
    for thread in &threads {
        shown.push(thread.shown(call).await?);
    }
    Ok(shown)
}

fn newest_first(one: &Thread, two: &Thread) -> Ordering {
    let last = |thread: &Thread| thread.0.last().map(|email| email.received_at.0);
    let first = |thread: &Thread| {
        thread
            .0
            .first()
            .map(|email| (email.received_at.0, email.id.clone()))
    };
    // Two whose last emails came at once stay in the order their first ones came.
    let later = last(two).cmp(&last(one));
    later.then_with(|| first(one).cmp(&first(two)))
}

/// Every email of a thread, with the labels any of them has.
pub async fn get(call: &Call, mailbox: &str, thread: &str) -> Result<Value, Error> {
    require_owned(call, mailbox).await?;
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "bot_email_messages" AS m WHERE {OF_THREAD} ORDER BY m."receivedAt", m."id""#
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &mailbox, &thread];
    let rows = call.db.rows(&sql, &params).await?;
    let emails = rows.into_iter().map(Message::read);
    let emails = Thread(emails.collect::<Result<_, _>>()?);
    if emails.0.is_empty() {
        return Err(refused(Kind::NotFound, "Thread not found"));
    }
    let mut messages = Vec::with_capacity(emails.0.len());
    for email in &emails.0 {
        let list = |index: usize| -> Result<Value, Error> {
            let list: Vec<String> = email.row.try_get(index)?;
            let list: Vec<Value> = list.into_iter().map(Value::from).collect();
            Ok(list.into())
        };
        let labels: Vec<Value> = email.labels.iter().map(|id| id.as_str().into()).collect();
        let message: Option<String> = email.row.try_get(13)?;
        let shown = Object::from_iter([
            ("id", Value::from(email.id.as_str())),
            ("threadId", email.thread.as_str().into()),
            ("mailboxId", email.mailbox.as_str().into()),
            ("messageId", message.into()),
            ("references", list(14)?),
            ("fromAddress", email.open(call, Part::Address).await?.into()),
            ("fromName", email.open(call, Part::Name).await?.into()),
            ("to", list(15)?),
            ("cc", list(16)?),
            ("subject", email.open(call, Part::Subject).await?.into()),
            ("text", email.open(call, Part::Text).await?.into()),
            ("sent", email.sent.into()),
            ("verified", email.row.try_get::<_, bool>(4)?.into()),
            ("readAt", at(email.read_at)),
            ("archivedAt", at(email.archived_at)),
            ("receivedAt", email.received_at.iso().into()),
            ("attachments", email.files(call)?.into()),
            ("labelIds", labels.into()),
        ]);
        messages.push(Value::from(shown));
    }
    let sql = format!(
        r#"SELECT label."id", label."botId", label."name", label."color", label."createdAt"
            FROM "email_labels" AS label WHERE label."id" IN (
                SELECT held."labelId" FROM "bot_email_message_labels" AS held
                JOIN "bot_email_messages" AS m ON m."id" = held."messageId" WHERE {OF_THREAD})"#
    );
    let rows = call.db.rows(&sql, &params).await?;
    let mut labels = rows
        .iter()
        .map(|row| label(row, 0))
        .collect::<Result<Vec<_>, _>>()?;
    labels.sort_by(|one, two| {
        let name = |label: &Value| label.at("name").as_str().unwrap_or_default().to_owned();
        compare(&name(one), &name(two))
    });
    let subject = messages
        .first()
        .map_or(Value::Undefined, |first| first.at("subject").clone());
    let shown = Object::from_iter([
        ("id", Value::from(thread)),
        ("mailboxId", mailbox.into()),
        ("subject", subject),
        ("messages", messages.into()),
        ("labels", labels.into()),
    ]);
    Ok(shown.into())
}

/// What changes about a thread's emails, up to one of them.
pub struct Change<'a> {
    pub mailbox: &'a str,
    pub thread: &'a str,
    pub through: Option<&'a str>,
    pub read: Option<bool>,
    pub archived: Option<bool>,
}

/// Marks a thread read or unread, or archives it or brings it back. Answers how many emails that
/// changed.
pub async fn change(call: &Call, change: &Change<'_>) -> Result<Value, Error> {
    require_owned(call, change.mailbox).await?;
    let (space, mailbox, thread) = (&call.actor.space_id, &change.mailbox, &change.thread);
    let mut last: (Option<Timestamp>, Option<&str>) = (None, None);
    if let Some(through) = change.through {
        let sql = format!(
            r#"SELECT m."receivedAt" FROM "bot_email_messages" AS m WHERE {OF_THREAD} AND m."id" = $4"#
        );
        let params: [&dyn Param; 4] = [space, mailbox, thread, &through];
        let row = call.db.first(&sql, &params).await?;
        let missing = || refused(Kind::NotFound, "Message not found in thread");
        let at = row.ok_or_else(missing)?.try_get(0)?;
        last = (Some(at), Some(through));
    }
    let set = async |column: &str, on: bool, fits: &str| -> Result<u64, Error> {
        let sql = format!(
            r#"UPDATE "bot_email_messages" AS m SET "{column}" = $4 WHERE {OF_THREAD} AND {fits}
                AND ($5::timestamp IS NULL OR m."receivedAt" < $5 OR (m."receivedAt" = $5 AND m."id" <= $6))"#
        );
        let now = on.then(Timestamp::now);
        let params: [&dyn Param; 6] = [space, mailbox, thread, &now, &last.0, &last.1];
        Ok(call.db.execute(&sql, &params).await?)
    };
    let mut updated = 0;
    if let Some(read) = change.read {
        let fits = if read {
            r#"m."readAt" IS NULL"#
        } else {
            r#"NOT m."sent""#
        };
        updated = set("readAt", read, fits).await?;
    }
    if let Some(archived) = change.archived {
        updated = updated.max(set("archivedAt", archived, "true").await?);
    }
    #[allow(clippy::cast_precision_loss)]
    let updated = updated as f64;
    let shown = Object::from_iter([
        ("threadId", Value::from(*thread)),
        ("updated", updated.into()),
    ]);
    Ok(shown.into())
}
