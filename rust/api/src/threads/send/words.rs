//! What a message says, and what it answers. Mirrors `reply-quotes.ts` and the reply part of
//! `thread-dispatch.ts` in `apps/api/src/threads`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::messages::quotes::{Quote, Said, quote};
use rakazo_db::content::RowRef;
use rakazo_db::query::Queries;
use rakazo_db::query::Transaction;

use super::{Given, Picked};
use crate::rpc::error::Error;
use crate::threads::asks::is_open;
use crate::threads::blocks::{
    Blocks, checked, is_delivery, is_question, kind, open, present, without_frame,
};
use crate::threads::messages::{Reader, authors};
use crate::threads::replies;

/// The message something is said about.
struct Source {
    id: String,
    role: String,
    bot: Option<String>,
    author: Option<String>,
    run: Option<String>,
    /// Its blocks, as they are stored.
    stored: Value,
}

impl Source {
    async fn all(
        tx: &Transaction,
        reader: &Reader<'_>,
        ids: &[String],
    ) -> Result<Vec<Self>, Error> {
        let sql = r#"SELECT "id", "role", "botId", "authorUserId", "runId", "blocks" FROM "messages"
            WHERE "id" = ANY($1) AND "threadId" = $2"#;
        let vault = reader.services.db.vault();
        let mut found = Vec::new();
        for row in tx.rows(sql, &[&ids, &reader.thread]).await? {
            let id: String = row.try_get(0)?;
            let at = RowRef {
                id: &id,
                owner: reader.thread,
                space_id: Some(reader.space),
            };
            found.push(Self {
                stored: open(vault, &at, "blocks", row.try_get(5)?).await?,
                role: row.try_get(1)?,
                bot: row.try_get(2)?,
                author: row.try_get(3)?,
                run: row.try_get(4)?,
                id,
            });
        }
        Ok(found)
    }

    /// The passage as the blocks hold it, or nothing when it is no text of theirs.
    async fn passage(&self, blocks: &[Value], hint: &str) -> Result<Option<String>, Error> {
        let (texts, hint) = (texts(blocks), hint.to_owned());
        let said = match self.role.as_str() {
            "user" => Said::Plain,
            _ => Said::Markdown,
        };
        let found = apart(move || {
            let texts: Vec<_> = texts.iter().map(String::as_str).collect();
            quote(&texts, &hint, &said)
        });
        match found.await? {
            Quote::Found(passage) => Ok(Some(passage)),
            Quote::Missing => Ok(None),
            // How a person's own message shows its marks only the TypeScript API knows.
            Quote::Formatted => Err(Error::Elsewhere),
        }
    }
}

/// The texts of a message that a person can quote.
fn texts(blocks: &[Value]) -> Vec<String> {
    if is_delivery(blocks) {
        return Vec::new();
    }
    let texts = blocks.iter().filter(|block| kind(block) == Some("text"));
    let texts = texts.filter_map(|block| {
        let block = without_frame(block.clone());
        Some(block.at("text").as_str()?.to_owned())
    });
    texts.collect()
}

/// Laying out Markdown can take a while, so it keeps no other call waiting.
async fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Error> {
    let failed = |_| Failure::new("A quoted message could not be read");
    Ok(tokio::task::spawn_blocking(work).await.map_err(failed)?)
}

/// What a message replies to.
#[derive(Default)]
pub struct Reply {
    /// The message, where it is still there.
    pub to: Option<String>,
    /// The words of it that are quoted. Empty words say that the message is gone.
    pub quote: Option<String>,
    pub preview: Value,
    /// The bot that wrote it.
    pub bot: Option<String>,
    /// The run that asks something in it.
    pub question: Option<String>,
}

pub struct Words {
    /// What the message keeps. The comments on what it quotes go before the rest.
    pub text: String,
    /// What the bot is told as the person's words. It reads the comments with their quotes.
    pub own: String,
    pub quotes: Option<Vec<Value>>,
    pub reply: Reply,
}

fn joined<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let parts = parts.filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join("\n\n")
}

impl Words {
    pub async fn read(tx: &Transaction, reader: &Reader<'_>, given: &Given) -> Result<Self, Error> {
        let text = given.text.clone();
        let mut words = Self {
            own: text.clone(),
            text,
            quotes: None,
            reply: Reply::default(),
        };
        let mut to = given.reply.clone();
        let mut first = None;
        if let Some(picked) = &given.quotes {
            let kept = words.pick(tx, reader, given, picked).await?;
            to = kept.first().map(|quote| quote.message.clone());
            to = to.or_else(|| Some(picked.first()?.message.clone()));
            first = kept.into_iter().next().map(|quote| quote.text);
        }
        let Some(to) = to.filter(|to| !to.is_empty()) else {
            return Ok(words);
        };
        let found = Source::all(tx, reader, std::slice::from_ref(&to)).await?;
        let Some(source) = found.into_iter().next() else {
            // The message is sent all the same, and says that what it answers is gone.
            words.reply.quote = Some(String::new());
            words.reply.preview = Value::Null;
            return Ok(words);
        };
        words.reply = reply(tx, reader, given, source, first).await?;
        Ok(words)
    }

    /// Keeps the passages that are text of their messages, and answers them. The comment on any
    /// other stays in the text.
    async fn pick(
        &mut self,
        tx: &Transaction,
        reader: &Reader<'_>,
        given: &Given,
        picked: &[Picked],
    ) -> Result<Vec<Picked>, Error> {
        let mut ids: Vec<String> = Vec::new();
        for quote in picked {
            if !ids.contains(&quote.message) {
                ids.push(quote.message.clone());
            }
        }
        let sources = Source::all(tx, reader, &ids).await?.into_iter();
        let sources = sources.map(|source| {
            let blocks = Blocks::of(reader.services, &source.id, source.stored.clone());
            (source, blocks.all)
        });
        let sources: Vec<_> = sources.collect();
        let (mut kept, mut lost) = (Vec::new(), Vec::new());
        for quote in picked {
            let mut sources = sources.iter();
            let passage = match sources.find(|(source, _)| source.id == quote.message) {
                Some((source, blocks)) => source.passage(blocks, &quote.text).await?,
                None => None,
            };
            match passage.filter(|passage| !passage.is_empty()) {
                Some(text) => kept.push(Picked {
                    text,
                    ..quote.clone()
                }),
                None => lost.push(quote.comment.as_str()),
            }
        }
        let lost = lost.into_iter();
        self.own = joined(lost.chain([trim(&given.text)]));
        if kept.is_empty() && self.own.is_empty() && !given.has_files() {
            let message = "The quoted passages are no longer in their messages.";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        let comments = kept.iter().map(|quote| quote.comment.as_str());
        self.text = joined(comments.chain([self.own.as_str()]));
        let quotes = kept.iter().map(|quote| {
            let comment = Some(quote.comment.as_str()).filter(|comment| !comment.is_empty());
            let quote = present([
                ("messageId", quote.message.as_str().into()),
                ("quote", quote.text.as_str().into()),
                ("comment", comment.map_or(Value::Undefined, Value::from)),
            ]);
            Value::from(quote)
        });
        let quotes: Vec<_> = quotes.collect();
        self.quotes = (!quotes.is_empty()).then_some(quotes);
        Ok(kept)
    }
}

async fn reply(
    tx: &Transaction,
    reader: &Reader<'_>,
    given: &Given,
    source: Source,
    picked: Option<String>,
) -> Result<Reply, Error> {
    let of_bot = source.role == "bot";
    let known = source.stored.as_array();
    let known = known.and_then(|blocks| checked(reader.services, blocks));
    let mut quote = picked;
    let mut question = None;
    let mut preview = Value::Null;
    if let Some(blocks) = known {
        let asks = |block: &Value| is_question(block) && is_open(block);
        if of_bot && blocks.iter().any(asks) {
            question.clone_from(&source.run);
        }
        let author = source.author.as_deref().unwrap_or_default();
        let author = authors(tx, [author].into_iter()).await?.remove(author);
        let bot = source.bot.as_deref().filter(|bot| !bot.is_empty());
        let bot = bot.map_or(Value::Undefined, Value::from);
        let role = source.role.clone();
        let shown = blocks.clone();
        preview = apart(move || replies::preview(&shown, &role, bot, author)).await?;
        if given.quotes.is_none() {
            quote = match &given.quote {
                Some(hint) => source.passage(&blocks, hint).await?,
                // What is attached is named in the preview. Only text is kept as a quote.
                None if preview.at("attachment").is_truthy() => None,
                None if given.from_page && preview.at("page").is_truthy() => None,
                None => preview.at("text").as_str().map(str::to_owned),
            };
            quote = quote.filter(|quote| given.quote.is_some() || !quote.is_empty());
        }
    }
    Ok(Reply {
        bot: source.bot.filter(|bot| of_bot && !bot.is_empty()),
        to: Some(source.id),
        quote,
        preview,
        question,
    })
}
