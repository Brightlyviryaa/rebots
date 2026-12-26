//! Chats. The live chat itself is still the TypeScript API's.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::json_text;
use rakazo_core::sealed::digest;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::TASK;
use rakazo_db::query::Queries;
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::{given, ok};
use crate::bots::assert_changeable;
use crate::memory::providers;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::runs::stop::{Part, stop_now};
use crate::stored::StoredShape;
use crate::threads::answer::{self, Answer};
use crate::threads::blocks::{Blocks, kind, may_read, present};
use crate::threads::messages::Reader;
use crate::threads::pages::{self, Asked};
use crate::threads::target::{Chat, Target};
use crate::threads::{
    cart, clear, diagnosis, export, follow_up, pictures, pins, react, reads, retry, send, snapshot,
    tool_questions,
};

pub const PROCEDURES: [(&str, Handler); 28] = procedures![
    "threads/addCartItem" => add_cart_item,
    "threads/answer" => answer,
    "threads/answerToolQuestion" => answer_tool_question,
    "threads/cart" => cart,
    "threads/clear" => clear,
    "threads/clearCart" => clear_cart,
    "threads/codeModeActivity" => code_mode_activity,
    "threads/diagnose" => diagnose,
    "threads/exportMarkdown" => export_markdown,
    "threads/followUp" => follow_up,
    "threads/get" => get,
    "threads/head" => head,
    "threads/markRead" => mark_read,
    "threads/markUnread" => mark_unread,
    "threads/messages" => messages,
    "threads/mute" => mute,
    "threads/pins" => list_pins,
    "threads/react" => react,
    "threads/retry" => retry,
    "threads/send" => send_message,
    "threads/sendWithRoutines" => send_with_routines,
    "threads/setPin" => set_pin,
    "threads/sideChats" => side_chats,
    "threads/skipImage" => skip_image,
    "threads/snooze" => snooze,
    "threads/startSideChat" => start_side_chat,
    "threads/stop" => stop,
    "threads/stopHelper" => stop_helper,
];

const SCRIPTS: StoredShape<'static> = StoredShape {
    table: "tasks",
    name: "codeModeActivity",
    shape: "",
};
/// How long the scripts a run wrote are shown.
const SCRIPTS_KEPT_MS: i64 = 7 * 24 * 60 * 60 * 1000;

fn is_on(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

async fn head(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    let cursor = target.head(&call.db).await?;
    let head = present([
        ("threadId", target.thread.into()),
        ("cursor", cursor.into()),
    ]);
    Ok(head.into())
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    let mut snapshot = snapshot::read(&call, &target).await?;
    snapshot.insert("spaceId", call.actor.space_id.as_str());
    Ok(snapshot.into())
}

async fn messages(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    let peer_runs = is_on(input.at("includePeerRuns"));
    let around = pages::around(&call.db, &reader, input.at("around"), peer_runs).await?;
    if let Some(page) = around {
        return Ok(page);
    }
    let asked = Asked {
        before: input.at("before").as_number(),
        peer_runs,
        receipts: is_on(input.at("includePeerReceipts")),
    };
    let page = pages::load(&call.db, &reader, asked, pages::SIZE).await?;
    let page = present([
        ("threadId", target.thread.as_str().into()),
        ("messages", page.messages.into()),
        ("olderCursor", page.older.into()),
    ]);
    Ok(page.into())
}

async fn export_markdown(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    export::export(&call.db, &Reader::of(&call, &target.thread), &target).await
}

async fn diagnose(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    target.assert_shown(&input)?;
    let message = input.at("messageId").as_str();
    let report = diagnosis::report(&call.db, &Reader::of(&call, &target.thread), message).await?;
    let hex = |digit: u8| matches!(digit, b'0'..=b'9' | b'a'..=b'f');
    let revision = call.services.site.revision.as_deref();
    let revision =
        revision.filter(|revision| (7..=40).contains(&revision.len()) && revision.bytes().all(hex));
    let short = revision.and_then(|revision| revision.get(..12).or(Some(revision)));
    Ok(match (report, short) {
        (Some(report), Some(short)) => format!("{report}\nRevision: {short}").into(),
        (report, _) => report.into(),
    })
}

async fn list_pins(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get_any(&call, &input).await?;
    pins::list(&call.db, &Reader::of(&call, &target.thread)).await
}

async fn set_pin(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    let wanted = is_on(input.at("pinned"));
    pins::set(&call.db, &reader, given(&input, "messageId"), wanted).await?;
    Ok(ok())
}

async fn cart(call: Call, input: Value) -> Result<Value, Error> {
    let checkout = input.at("checkout");
    let target = match checkout.is_truthy() {
        true => Target::get(&call, &input).await?,
        false => Target::get_any(&call, &input).await?,
    };
    target.assert_shown(&input)?;
    let reader = Reader::of(&call, &target.thread);
    if checkout.is_truthy() {
        cart::assert_checkout(&call.db, &reader, &target, checkout).await?;
    }
    cart::list(&call.db, &reader).await
}

async fn add_cart_item(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    target.assert_shown(&input)?;
    let index = input.at("index").as_number().unwrap_or_default();
    let reader = Reader::of(&call, &target.thread);
    cart::add(&call.db, &reader, given(&input, "messageId"), index).await?;
    Ok(ok())
}

async fn clear_cart(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    target.assert_shown(&input)?;
    let only = input.at("only").as_array().unwrap_or_default();
    cart::clear(&call.db, &Reader::of(&call, &target.thread), only).await?;
    Ok(ok())
}

/// The chats members started beside a message, each named by the question it began with.
async fn side_chats(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let sql = r#"SELECT side."id", side."sideChatOfMessageId", first."id", first."blocks"
        FROM "threads" AS side
        JOIN "messages" AS anchor ON anchor."id" = side."sideChatOfMessageId" AND anchor."threadId" = $2
        CROSS JOIN LATERAL (
            SELECT "id", "blocks" FROM "messages"
            WHERE "threadId" = side."id" AND "role" = 'user' ORDER BY "seq" LIMIT 1
        ) AS first
        WHERE side."memberUserId" = $1 ORDER BY side."createdAt""#;
    let params: [&dyn Param; 2] = [&call.actor.user_id, &target.thread];
    let mut chats = Vec::new();
    for row in call.db.rows(sql, &params).await? {
        let (id, anchor): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let first: String = row.try_get(2)?;
        let at = RowRef {
            id: &first,
            owner: &id,
            space_id: Some(&call.actor.space_id),
        };
        let blocks = Blocks::open(&call.services, &at, row.try_get(3)?).await?;
        let mut texts = blocks
            .all
            .iter()
            .filter(|block| kind(block) == Some("text"));
        let question = texts.next().and_then(|block| block.at("text").as_str());
        let chat = present([
            ("question", question.unwrap_or_default().into()),
            ("id", id.into()),
            ("messageId", anchor.into()),
        ]);
        chats.push(Value::from(chat));
    }
    Ok(chats.into())
}

async fn start_side_chat(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let message = given(&input, "messageId");
    let sql = r#"SELECT "blocks" FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
    let row = call.db.first(sql, &[&message, &target.thread]).await?;
    let row = row.ok_or(Error::Missing)?;
    let at = RowRef {
        id: message,
        owner: &target.thread,
        space_id: Some(space),
    };
    let blocks = Blocks::open(&call.services, &at, row.try_get(0)?).await?;
    if !may_read(&blocks.all, user) {
        return Err(Error::Missing);
    }
    let nonce = input.at("clientNonce").as_str();
    let id = match nonce.filter(|nonce| !nonce.is_empty()) {
        // Asked again, the same chat takes what is sent, so that it is not sent twice.
        Some(nonce) => digest(json_text(&[&target.thread, user, nonce])),
        None => row_id::create()?,
    };
    let sql = r#"INSERT INTO "threads" ("id", "spaceId", "userId", "memberUserId", "sideChatOfMessageId")
        VALUES ($1, $2, $3, $3, $4) ON CONFLICT ("id") DO NOTHING"#;
    let params: [&dyn Param; 4] = [&id, space, user, &message];
    call.db.execute(sql, &params).await?;
    let chat: Object = [("id", id)].into_iter().collect();
    Ok(chat.into())
}

/// The scripts a person's own run wrote for a message in a chat that is not a group's.
async fn code_mode_activity(call: Call, input: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let thread = given(&input, "threadId");
    let sql = r#"SELECT run."id", task."id", task."codeModeActivity" FROM "messages" AS message
        JOIN "threads" AS thread ON thread."id" = message."threadId"
        JOIN "runs" AS run ON run."id" = message."runId"
        JOIN "tasks" AS task ON task."id" = run."taskId"
        WHERE message."id" = $1 AND thread."id" = $2 AND thread."spaceId" = $3 AND thread."userId" = $4
            AND thread."groupId" IS NULL AND run."spaceId" = $3 AND run."userId" = $4
            AND run."threadId" = $2 AND task."createdAt" >= $5"#;
    let since = Timestamp(Timestamp::now().0 - SCRIPTS_KEPT_MS);
    let message = given(&input, "messageId");
    let params: [&dyn Param; 5] = [&message, &thread, space, user, &since];
    let none = || Ok(Vec::<Value>::new().into());
    let Some(row) = call.db.first(sql, &params).await? else {
        return none();
    };
    let (run, task): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let Some(stored) = row.try_get::<_, Option<String>>(2)? else {
        return none();
    };
    let at = RowRef {
        id: &task,
        owner: thread,
        space_id: Some(space),
    };
    let vault = call.services.db.vault();
    let opened = vault
        .open_text(&TASK, &at, "codeModeActivity", stored)
        .await?;
    if opened.is_empty() {
        return none();
    }
    let shown = serde_json::from_str::<serde_json::Value>(&opened).ok();
    let shown = shown.and_then(|records| {
        let procedure = call
            .services
            .contract
            .procedure("threads/codeModeActivity")?;
        let records = Value::from(records);
        // Each names the run that wrote it, which is not shown.
        let runs = records.as_array()?.iter();
        let runs = runs.map(|record| Some(record.at("runId").as_str()? == run));
        let runs: Vec<bool> = runs.collect::<Option<_>>()?;
        let Value::Array(shown) = procedure.part(&[], &records)? else {
            return None;
        };
        let own = shown.into_iter().zip(runs).filter(|(_, own)| *own);
        Some(own.map(|(record, _)| record).collect::<Vec<_>>())
    });
    Ok(shown.ok_or_else(|| SCRIPTS.refused(&task))?.into())
}

async fn mark_read(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let displayed = input.at("displayedSeq").as_number();
    let reader = Reader::of(&call, &target.thread);
    let (divider, answer) = reads::read(&call.db, &reader, displayed).await?;
    if divider.is_some() {
        call.services
            .signals
            .space_changed(&call.actor.space_id, "runs");
    }
    Ok(answer)
}

async fn mark_unread(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    let message = input.at("messageId").as_str();
    match message.filter(|message| !message.is_empty()) {
        Some(message) => {
            reads::unread_from(&call.db, &reader, message).await?;
            // A question past the place the reader is at now is listed again.
            call.services
                .signals
                .space_changed(&call.actor.space_id, "runs");
        }
        None => reads::unread(&call.db, &reader).await?,
    }
    Ok(ok())
}

async fn snooze(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    reads::snooze(&call.db, &reader, input.at("until")).await?;
    Ok(ok())
}

async fn mute(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    let muted = is_on(input.at("muted"));
    match &target.chat {
        Chat::Bot(bot) => reads::mute_bot(&call.db, &reader, &bot.id, muted).await?,
        Chat::Group { .. } => reads::mute(&call.db, &reader, muted).await?,
    }
    Ok(ok())
}

async fn answer(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    target.assert_shown(&input)?;
    answer_card(&call, &target.thread, &input).await
}

/// Answers a card of a chat of the member.
pub async fn answer_card(call: &Call, thread: &str, input: &Value) -> Result<Value, Error> {
    if !answer::give(call, thread, &Answer::given(input)).await? {
        let message = "This prompt is no longer awaiting an answer";
        return Err(Refused::new("CONFLICT", 409, message).into());
    }
    Ok(ok())
}

async fn answer_tool_question(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let reader = Reader::of(&call, &target.thread);
    let accepted = input.at("action").as_str() == Some("accept");
    let values = accepted.then(|| input.at("values"));
    let seq = tool_questions::answer(&call.db, &reader, given(&input, "messageId"), values).await?;
    // The call that waits hears it through the chat's events, wherever it runs.
    if let Some(seq) = seq {
        call.services.signals.thread_changed(&target.thread, seq);
    }
    Ok(ok())
}

async fn follow_up(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    target.assert_shown(&input)?;
    let nonce = input.at("clientNonce").as_str();
    follow_up::send(&call, &target, given(&input, "text"), nonce).await?;
    Ok(ok())
}

async fn send_message(call: Call, input: Value) -> Result<Value, Error> {
    let given = send::Given::read(&call, &input);
    let sent = send::send(&call, &input, &given, None).await?;
    Ok(sent.map_or(Value::Undefined, Value::from))
}

async fn send_with_routines(call: Call, input: Value) -> Result<Value, Error> {
    send::routines::send_with(&call, &input).await
}

async fn react(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let given = react::Given {
        message: given(&input, "messageId"),
        emoji: given(&input, "reaction"),
        nonce: given(&input, "clientNonce"),
    };
    let run = react::add(&call, &target, &given).await?;
    let runs: Vec<Value> = run.into_iter().map(Value::from).collect();
    Ok(present([("ok", true.into()), ("runIds", runs.into())]).into())
}

async fn skip_image(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let (message, artifact) = (given(&input, "messageId"), given(&input, "artifactId"));
    pictures::skip(&call, &target, message, artifact).await?;
    Ok(ok())
}

async fn retry(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let run = retry::again(&call, &target, given(&input, "runId")).await?;
    Ok(present([("runId", run.into())]).into())
}

/// Empties a chat. Where it is everyone's, that takes who may change its bot.
async fn clear(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let sql = r#"SELECT "memberUserId" FROM "threads" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&target.thread]).await?;
    let member: Option<String> = row.ok_or(Error::Missing)?.try_get(0)?;
    if member.is_none() {
        if let Chat::Bot(bot) = &target.chat {
            assert_changeable(&call.db, &call.actor, &bot.id).await?;
        }
        // Another service has to forget it too, which only the TypeScript API can ask it to.
        if providers::serves(&call).await? {
            return Err(Error::Elsewhere);
        }
    }
    Box::pin(clear::clear(&call, &target, member.as_deref())).await?;
    Ok(ok())
}

/// Stops all that goes on in a chat.
async fn stop(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let bots = match &target.chat {
        Chat::Bot(bot) => vec![bot.id.clone()],
        Chat::Group { members, .. } => members.iter().map(|member| member.bot.clone()).collect(),
    };
    stop_now(&call, &target.thread, Part::All(&bots, None)).await?;
    Ok(ok())
}

/// Stops the helper whose card this is.
async fn stop_helper(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let card = given(&input, "messageId");
    stop_now(&call, &target.thread, Part::Helper(card)).await?;
    Ok(ok())
}
