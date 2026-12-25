//! The mailboxes of a person's bots. Mirrors `apps/api/src/routes/mail.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};

use super::{given, ok};
use crate::mail::threads::{Change, Wanted};
use crate::mail::{self, labels, threads};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 9] = procedures![
    "mail/labels/create" => create_label,
    "mail/labels/delete" => delete_label,
    "mail/labels/list" => list_labels,
    "mail/labels/setOnThread" => set_labels,
    "mail/mailboxes" => mailboxes,
    "mail/send" => send,
    "mail/setThreadState" => change,
    "mail/thread" => thread,
    "mail/threads" => list,
];

fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "mail");
}

async fn mailboxes(call: Call, _: Value) -> Result<Value, Error> {
    let boxes = mail::mailboxes(&call).await?;
    let boxes: Vec<Value> = boxes.into_iter().map(Value::from).collect();
    Ok(boxes.into())
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    #[allow(clippy::cast_possible_truncation)]
    let limit = input.at("limit").as_number().map(|limit| limit as i32);
    let wanted = Wanted {
        mailbox: input.at("mailboxId").as_str(),
        folder: given(&input, "folder"),
        label: input.at("labelId").as_str(),
        search: input.at("search").as_str(),
        limit,
    };
    let threads = threads::list(&call, &wanted).await?;
    Ok(Object::from_iter([("threads", Value::from(threads))]).into())
}

async fn thread(call: Call, input: Value) -> Result<Value, Error> {
    threads::get(&call, given(&input, "mailboxId"), given(&input, "threadId")).await
}

async fn change(call: Call, input: Value) -> Result<Value, Error> {
    let flag = |name: &str| match input.at(name) {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    };
    let change = Change {
        mailbox: given(&input, "mailboxId"),
        thread: given(&input, "threadId"),
        through: input.at("throughMessageId").as_str(),
        read: flag("read"),
        archived: flag("archived"),
    };
    let updated = threads::change(&call, &change).await?;
    changed(&call);
    Ok(updated)
}

/// Where bots can send email, the TypeScript API still does.
async fn send(call: Call, input: Value) -> Result<Value, Error> {
    mail::require_owned(&call, given(&input, "mailboxId")).await?;
    Err(ClientError::new(Kind::BadRequest, "This server can't send email.").into())
}

async fn list_labels(call: Call, input: Value) -> Result<Value, Error> {
    Ok(labels::list(&call, given(&input, "mailboxId"))
        .await?
        .into())
}

async fn create_label(call: Call, input: Value) -> Result<Value, Error> {
    let (mailbox, name) = (given(&input, "mailboxId"), given(&input, "name"));
    let label = labels::create(&call, mailbox, name, input.at("color").as_str()).await?;
    changed(&call);
    Ok(label)
}

async fn delete_label(call: Call, input: Value) -> Result<Value, Error> {
    labels::delete(&call, given(&input, "mailboxId"), given(&input, "labelId")).await?;
    changed(&call);
    Ok(ok())
}

async fn set_labels(call: Call, input: Value) -> Result<Value, Error> {
    let ids = input.at("labelIds").as_array().unwrap_or_default();
    let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
    let (mailbox, thread) = (given(&input, "mailboxId"), given(&input, "threadId"));
    let labels = labels::set(&call, mailbox, thread, &ids).await?;
    changed(&call);
    Ok(labels.into())
}
