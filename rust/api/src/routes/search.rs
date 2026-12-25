//! Searching a Space: chats, files, links, routines and what was said. Mirrors
//! `apps/api/src/content/search.ts`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{json_text, trim};
use rakazo_core::names::is_readable;
use rakazo_core::search::{Wanted, escape_json_wildcards, escape_wildcards, links};
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::search::Domain;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::{given, space_owner};
use crate::artifacts::LISTED;
use crate::bots;
use crate::inbox::GROUP_MIN;
use crate::routines;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::blocks::{Blocks, kind, present};

pub const PROCEDURES: [(&str, Handler); 1] = procedures!["search/query" => query];

const HITS: usize = 25;
/// Few names, so what chats hold keeps most of the room.
const CHATS: usize = 5;
/// Newest sealed messages read when no word of the query is long enough to be indexed.
const UNINDEXED: usize = 200;
/// Messages read at a time, and how often: they can hold the words of a query without the phrase.
const PAGE: usize = 100;
const PAGES: usize = 5;

/// The chat a hit is in.
#[derive(Clone)]
struct Place {
    group: bool,
    id: String,
    name: String,
}

struct Hit {
    kind: &'static str,
    place: Place,
    title: String,
    snippet: String,
    message: Option<(String, i32)>,
    artifact: Option<String>,
    routine: Option<String>,
    url: Option<String>,
}

impl Hit {
    fn new(kind: &'static str, place: Place, title: String, snippet: String) -> Self {
        Self {
            kind,
            place,
            title,
            snippet,
            message: None,
            artifact: None,
            routine: None,
            url: None,
        }
    }

    fn shown(self) -> Object {
        let Place { group, id, name } = self.place;
        let (own, own_name) = match group {
            true => ("groupId", "groupName"),
            false => ("botId", "botName"),
        };
        let (message, seq) = self.message.unzip();
        present([
            ("kind", self.kind.into()),
            (own, id.into()),
            (own_name, name.into()),
            ("title", self.title.into()),
            ("snippet", self.snippet.into()),
            ("messageId", optional(message)),
            ("seq", seq.map_or(Value::Undefined, Value::from)),
            ("artifactId", optional(self.artifact)),
            ("routineId", optional(self.routine)),
            ("url", optional(self.url)),
        ])
    }
}

fn optional(text: Option<String>) -> Value {
    text.map_or(Value::Undefined, Value::from)
}

/// Hits up to a number, each once.
struct Bucket {
    hits: Vec<Hit>,
    known: HashSet<String>,
    most: usize,
}

impl Bucket {
    fn new(most: usize) -> Self {
        Self {
            hits: Vec::new(),
            known: HashSet::new(),
            most,
        }
    }

    fn is_full(&self) -> bool {
        self.hits.len() >= self.most
    }

    fn push(&mut self, hit: Hit) {
        if self.is_full() {
            return;
        }
        let part = |part: &Option<String>| part.clone().unwrap_or_default();
        let message = hit.message.as_ref().map(|(id, _)| id.clone());
        let key = [
            hit.kind.to_owned(),
            hit.place.id.clone(),
            part(&message),
            part(&hit.artifact),
            part(&hit.routine),
            part(&hit.url),
        ];
        if self.known.insert(key.join(":")) {
            self.hits.push(hit);
        }
    }
}

/// The parameters of a statement, each named as it is added.
#[derive(Default, Clone)]
struct Params<'a>(Vec<&'a dyn Param>);

impl<'a> Params<'a> {
    fn add(&mut self, value: &'a dyn Param) -> String {
        self.0.push(value);
        format!("${}", self.0.len())
    }
}

/// Who asks for what.
struct Search<'a> {
    call: &'a Call,
    query: &'a str,
    wanted: Wanted,
    /// Finds the query in a name, as `ILIKE` reads it.
    like: String,
    /// Whether the member owns the Space, and so sees every bot.
    owner: bool,
    /// The groups that can be opened: not archived, and with enough bots that are not.
    groups: Vec<String>,
}

async fn query(call: Call, input: Value) -> Result<Value, Error> {
    let query = trim(given(&input, "q"));
    // Nothing stored holds a NUL.
    let hits = if query.is_empty() || query.contains('\0') {
        Vec::new()
    } else {
        find(&call, query).await?
    };
    let hits: Vec<Value> = hits.into_iter().map(|hit| hit.shown().into()).collect();
    Ok(Object::from_iter([("hits", Value::from(hits))]).into())
}

async fn find(call: &Call, query: &str) -> Result<Vec<Hit>, Error> {
    let sql = format!(
        r#"SELECT g."id" FROM "chat_groups" AS g WHERE g."spaceId" = $1 AND g."archivedAt" IS NULL AND (
            SELECT count(*) FROM "chat_group_members" AS held JOIN "bots" AS bot ON bot."id" = held."botId"
            WHERE held."groupId" = g."id" AND bot."archivedAt" IS NULL
        ) >= {GROUP_MIN}"#
    );
    let groups = call.db.rows(&sql, &[&call.actor.space_id]).await?;
    let groups = groups.iter().map(|row| row.try_get(0));
    let search = Search {
        call,
        query,
        wanted: Wanted::new(query),
        like: format!("%{}%", escape_wildcards(query)),
        owner: space_owner(call).await?,
        groups: groups.collect::<Result<_, _>>()?,
    };
    let mut chats = search.chats().await?;
    let mut found = Bucket::new(HITS.saturating_sub(chats.len()));
    search.fill(&mut found).await?;
    chats.append(&mut found.hits);
    Ok(chats)
}

impl Search<'_> {
    /// Which rows of `bot` the member may see. The parameter holds their id.
    fn visible(&self, user: &str) -> String {
        if self.owner {
            return format!("{user}::text IS NOT NULL");
        }
        bots::visible("bot", user)
    }

    /// Bots and groups by their name.
    async fn chats(&self) -> Result<Vec<Hit>, Error> {
        let actor = &self.call.actor;
        let sql = format!(
            r#"SELECT bot."id", bot."name", bot."description" FROM "bots" AS bot
            WHERE bot."spaceId" = $1 AND bot."archivedAt" IS NULL
                AND (bot."name" ILIKE $3 OR bot."description" ILIKE $3) AND {}
            ORDER BY bot."id" LIMIT {CHATS}"#,
            self.visible("$2")
        );
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &self.like];
        let mut hits = Vec::new();
        for row in self.call.db.rows(&sql, &params).await? {
            let about: Option<String> = row.try_get(2)?;
            let about = about.filter(|about| !about.is_empty());
            hits.push(conversation(place(&row, false, 0)?, about)?);
        }
        let sql = format!(
            r#"SELECT g."id", g."name" FROM "chat_groups" AS g
            WHERE g."spaceId" = $1 AND g."id" = ANY($2) AND g."name" ILIKE $3
            ORDER BY g."id" LIMIT {CHATS}"#
        );
        let params: [&dyn Param; 3] = [&actor.space_id, &self.groups, &self.like];
        for row in self.call.db.rows(&sql, &params).await? {
            hits.push(conversation(place(&row, true, 0)?, None)?);
        }
        Ok(hits)
    }

    async fn fill(&self, found: &mut Bucket) -> Result<(), Error> {
        for group in [false, true] {
            self.files(found, group).await?;
            if found.is_full() {
                return Ok(());
            }
        }
        self.routines(found).await?;
        if found.is_full() {
            return Ok(());
        }
        self.messages(found).await
    }

    /// Files by their name, each with the newest message of its chat that holds it.
    async fn files(&self, found: &mut Bucket, group: bool) -> Result<(), Error> {
        let mut params = Params::default();
        let space = params.add(&self.call.actor.space_id);
        let like = params.add(&self.like);
        let (chat, within, shown) = if group {
            (
                r#""chat_groups" AS chat ON chat."id" = file."groupId""#,
                format!(r#"file."groupId" = ANY({})"#, params.add(&self.groups)),
                r#"t."groupId" = file."groupId" AND t."memberUserId" IS NULL"#.to_owned(),
            )
        } else {
            let user = params.add(&self.call.actor.user_id);
            let visible = bots::visible("chat", &user);
            let visible = if self.owner { "true" } else { &visible };
            (
                r#""bots" AS chat ON chat."id" = file."botId""#,
                format!(
                    r#"file."groupId" IS NULL AND chat."archivedAt" IS NULL AND {visible}
                    AND (file."memberUserId" IS NULL OR file."memberUserId" = {user})"#
                ),
                format!(
                    r#"coalesce(t."botId", t."memberBotId") = file."botId" AND {}"#,
                    shown_chat("chat", &user)
                ),
            )
        };
        let sql = format!(
            r#"SELECT chat."id", chat."name", file."id", file."name", file."mimeType", file."size",
                message."id", message."seq"
            FROM (SELECT file.* FROM "artifacts" AS file JOIN {chat}
                WHERE file."spaceId" = {space} AND file."name" ILIKE {like} AND {within} AND {LISTED}
                ORDER BY file."id" LIMIT {HITS}) AS file
            JOIN {chat}
            JOIN LATERAL (
                SELECT m."id", m."seq" FROM "messages" AS m JOIN "threads" AS t ON t."id" = m."threadId"
                WHERE t."spaceId" = {space} AND {shown} AND m."blocks"::text ILIKE ('%' || file."id" || '%')
                ORDER BY m."createdAt" DESC LIMIT 1
            ) AS message ON true
            ORDER BY file."id""#
        );
        for row in self.call.db.rows(&sql, &params.0).await? {
            let (kind, size): (String, i32) = (row.try_get(4)?, row.try_get(5)?);
            let place = place(&row, group, 0)?;
            found.push(Hit {
                artifact: row.try_get(2)?,
                message: Some((row.try_get(6)?, row.try_get(7)?)),
                ..Hit::new(
                    "file",
                    place,
                    row.try_get(3)?,
                    format!("{kind}, {size} bytes"),
                )
            });
        }
        Ok(())
    }

    /// Routines by their name and what they ask.
    async fn routines(&self, found: &mut Bucket) -> Result<(), Error> {
        let actor = &self.call.actor;
        let sql = format!(
            r#"SELECT bot."id", bot."name", routine."id", routine."name", routine."prompt"
            FROM "routines" AS routine JOIN "bots" AS bot ON bot."id" = routine."botId"
            WHERE routine."spaceId" = $1 AND (routine."name" ILIKE $3 OR routine."prompt" ILIKE $3)
                AND bot."archivedAt" IS NULL AND {} AND {}
            ORDER BY routine."id" LIMIT {HITS}"#,
            self.visible("$2"),
            routines::visible("$2")
        );
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &self.like];
        for row in self.call.db.rows(&sql, &params).await? {
            let prompt: String = row.try_get(4)?;
            let snippet = self.wanted.snippet(&prompt);
            found.push(Hit {
                routine: row.try_get(2)?,
                ..Hit::new("routine", place(&row, false, 0)?, row.try_get(3)?, snippet)
            });
        }
        Ok(())
    }

    /// How messages that may say it are found: by their sealed index, or by their text where they
    /// are not sealed.
    async fn matching(&self) -> Result<Match, Error> {
        let vault = self.call.services.db.vault();
        let space = &self.call.actor.space_id;
        let words = vault.search_tokens(space, self.query, Domain::Prefix);
        let pairs = vault.search_tokens(space, self.query, Domain::HanPair);
        let (words, pairs) = tokio::try_join!(words, pairs)?;
        // Nothing of a Space without keys was ever sealed.
        let sealed = !words.is_empty();
        let known = |lists: Vec<Vec<i32>>| lists.into_iter().filter(|list| !list.is_empty());
        Ok(Match {
            sealed,
            text: format!("%{}%", escape_json_wildcards(self.query)),
            words: known(words).collect(),
            pairs: known(pairs).filter(|_| sealed).collect(),
        })
    }

    /// What was said, and links in it, newest first.
    async fn messages(&self, found: &mut Bucket) -> Result<(), Error> {
        let matching = self.matching().await?;
        for group in [false, true] {
            let mut params = Params::default();
            let space = params.add(&self.call.actor.space_id);
            let (chat, within) = if group {
                (
                    r#""chat_groups" AS chat ON chat."id" = t."groupId""#,
                    format!(r#"chat."id" = ANY({})"#, params.add(&self.groups)),
                )
            } else {
                let user = params.add(&self.call.actor.user_id);
                let visible = bots::visible("chat", &user);
                let visible = if self.owner { "true" } else { &visible };
                (
                    r#""bots" AS chat ON chat."id" = coalesce(t."botId", t."memberBotId")"#,
                    format!(
                        r#"chat."archivedAt" IS NULL AND {visible} AND {}"#,
                        shown_chat("chat", &user)
                    ),
                )
            };
            // A delivery is a bot's prompt, which its chat hides. It is left out here, so that many
            // of them cannot fill the pages.
            let from = format!(
                r#"FROM "messages" AS m JOIN "threads" AS t ON t."id" = m."threadId"
                JOIN {chat} AND chat."spaceId" = t."spaceId"
                WHERE t."spaceId" = {space} AND {within} AND NOT (m."blocks" @> '[{{"kind":"delivery"}}]')"#
            );
            let scope = Scope {
                search: self,
                group,
                from,
                params,
            };
            if scope.read(&matching, found).await? {
                return Ok(());
            }
        }
        Ok(())
    }
}

impl Search<'_> {
    /// Adds the message if it says the query, and links in it that do.
    fn said(&self, blocks: Vec<Value>, place: &Place, (id, seq): (&str, i32), found: &mut Bucket) {
        let hit = |kind, title: &str, snippet| Hit {
            message: Some((id.to_owned(), seq)),
            ..Hit::new(kind, place.clone(), title.to_owned(), snippet)
        };
        let mut says = false;
        let texts = blocks.iter().filter(|block| kind(block) == Some("text"));
        for text in texts.filter_map(|block| block.at("text").as_str()) {
            if self.wanted.is_in(text) {
                says = true;
                found.push(hit("message", &place.name, self.wanted.snippet(text)));
            }
            for url in links(text).into_iter().filter(|url| self.wanted.is_in(url)) {
                found.push(Hit {
                    url: Some(url.to_owned()),
                    ..hit("link", url, self.wanted.snippet(text))
                });
            }
        }
        if !says
            && self
                .wanted
                .is_in(&json_text(&serde_json::Value::from(Value::from(blocks))))
        {
            found.push(hit("message", &place.name, self.query.to_owned()));
        }
    }
}

/// Whether thread `t` is the chat the member sees of a bot: a private bot's is their own, never the
/// shared one.
fn shown_chat(bot: &str, user: &str) -> String {
    format!(
        r#"((t."botId" IS NOT NULL AND {bot}."conversationMode" = 'shared')
            OR (t."memberUserId" = {user} AND {bot}."conversationMode" = 'private'))"#
    )
}

/// What a message that may say it holds.
struct Match {
    /// Whether the Space has keys, so that messages may be sealed.
    sealed: bool,
    /// The text of one that is not.
    text: String,
    /// The words the query begins, a list for each key of the Space.
    words: Vec<Vec<i32>>,
    /// Its pairs of Han characters.
    pairs: Vec<Vec<i32>>,
}

const NEWEST: &str = r#"ORDER BY m."createdAt" DESC, m."id" DESC"#;

/// Chats of one kind.
struct Scope<'a> {
    search: &'a Search<'a>,
    group: bool,
    from: String,
    params: Params<'a>,
}

impl Scope<'_> {
    /// Adds what these messages say. True when there is no more room.
    async fn read(&self, matching: &Match, found: &mut Bucket) -> Result<bool, Error> {
        let mut params = self.params.clone();
        let text = format!(r#"m."blocks"::text ILIKE {}"#, params.add(&matching.text));
        let mut holding = Vec::new();
        for list in matching.words.iter().chain(&matching.pairs) {
            holding.push(format!(r#"m."searchTokens" @> {}"#, params.add(list)));
        }
        let pairs = holding.split_off(matching.words.len());
        let indexed = r#"coalesce(cardinality(m."searchTokens"), 0) > 0"#;
        let (words, limit, pages) = if !matching.sealed {
            (text, HITS, 1)
        } else if holding.is_empty() && pairs.is_empty() {
            (format!("({indexed} OR {text})"), UNINDEXED, 1)
        } else {
            holding.push(format!("(NOT {indexed} AND {text})"));
            (format!("({})", holding.join(" OR ")), PAGE, PAGES)
        };
        let from = &self.from;
        if pairs.is_empty() {
            for page in 0..pages {
                let offset = page * limit;
                let rest = format!("AND {words} {NEWEST} LIMIT {limit} OFFSET {offset}");
                let read = self.add(&rest, &params, found).await?;
                if found.is_full() {
                    return Ok(true);
                }
                if read < limit {
                    break;
                }
            }
            return Ok(false);
        }
        // Each index gets a window of its own: what one finds may be older than all the other does.
        let window = |holds: &str| {
            let most = limit * pages;
            format!(r#"(SELECT m."id", m."createdAt" {from} AND {holds} {NEWEST} LIMIT {most})"#)
        };
        let (words, pairs) = (window(&words), window(&format!("({})", pairs.join(" OR "))));
        let sql = format!(r#"SELECT m."id" FROM ({words} UNION {pairs}) AS m {NEWEST}"#);
        let ids = self.search.call.db.rows(&sql, &params.0).await?;
        let ids = ids.iter().map(|row| row.try_get(0));
        let ids: Vec<String> = ids.collect::<Result<_, _>>()?;
        for ids in ids.chunks(limit) {
            let mut params = self.params.clone();
            let ids = params.add(&ids);
            let rest = format!(r#"AND m."id" = ANY({ids}) {NEWEST}"#);
            self.add(&rest, &params, found).await?;
            if found.is_full() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Adds what a page of these messages says, and answers how many there were.
    async fn add(
        &self,
        rest: &str,
        params: &Params<'_>,
        found: &mut Bucket,
    ) -> Result<usize, Error> {
        let Search { call, .. } = self.search;
        let sql = format!(
            r#"SELECT chat."id", chat."name", m."id", m."seq", m."threadId", m."blocks" {} {rest}"#,
            self.from
        );
        let rows = call.db.rows(&sql, &params.0).await?;
        for row in &rows {
            let (id, thread): (String, String) = (row.try_get(2)?, row.try_get(4)?);
            let at = RowRef {
                id: &id,
                owner: &thread,
                space_id: Some(&call.actor.space_id),
            };
            let blocks = Blocks::open(&call.services, &at, row.try_get(5)?).await?;
            let place = place(row, self.group, 0)?;
            self.search
                .said(blocks.all, &place, (&id, row.try_get(3)?), found);
        }
        Ok(rows.len())
    }
}

fn place(row: &Row, group: bool, at: usize) -> Result<Place, Error> {
    Ok(Place {
        group,
        id: row.try_get(at)?,
        name: row.try_get(at + 1)?,
    })
}

fn conversation(place: Place, about: Option<String>) -> Result<Hit, Error> {
    let name = trim(&place.name);
    let name = if is_readable(name)? { name } else { "" };
    let snippet = about.unwrap_or_else(|| name.to_owned());
    let title = place.name.clone();
    Ok(Hit::new("conversation", place, title, snippet))
}
