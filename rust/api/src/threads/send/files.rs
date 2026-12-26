//! What a message brings along: files that were uploaded for it, and apps to use. Mirrors
//! `resolveSendAttachments` in `apps/api/src/content/artifacts.ts`, what is beside it, and
//! `resolveOwnedConnectorDisplayNames` in `thread-target.ts`.

use rakazo_contract::value::Value;
use rakazo_core::attachments::is_image;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::messages::attached;
use rakazo_db::Row;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;

use super::Given;
use crate::organizations::item_in;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::present;

/// The chat the files were uploaded for.
pub enum Place<'a> {
    Bot {
        id: &'a str,
        /// Whose own chat it is. A private file only goes into that.
        member: Option<&'a str>,
    },
    Group {
        id: &'a str,
        bots: &'a [String],
    },
}

struct File {
    id: String,
    name: String,
    kind: String,
    size: i32,
}

#[derive(Default)]
pub struct Files {
    files: Vec<File>,
    /// The names of the apps the bot is to use.
    apps: Vec<String>,
}

/// The rows by their ids, which come first in them, or nothing when one is missing.
fn in_order<T>(
    ids: &[String],
    rows: &[Row],
    read: impl Fn(&Row) -> Result<T, Error>,
) -> Result<Vec<T>, Error> {
    let mut found = Vec::with_capacity(ids.len());
    for id in ids {
        let mut rows = rows.iter();
        let row = rows.find(|row| row.try_get::<_, &str>(0).is_ok_and(|found| found == id));
        found.push(read(row.ok_or(Error::Missing)?)?);
    }
    Ok(found)
}

impl Files {
    pub async fn of(
        call: &Call,
        tx: &Transaction,
        given: &Given,
        place: &Place<'_>,
    ) -> Result<Self, Error> {
        let most = call.services.site.attachments;
        if given.files.len() as i64 > most.into() {
            let message = format!("At most {most} attachments per message");
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        let mut files = Vec::new();
        if !given.files.is_empty() {
            let space = &call.actor.space_id;
            let columns = r#"SELECT "id", "name", "mimeType", "size" FROM "artifacts" WHERE "id" = ANY($1) AND "spaceId" = $2"#;
            let rows = match place {
                Place::Bot { id, member } => {
                    let sql = format!(
                        r#"{columns} AND "botId" = $3 AND "groupId" IS NULL
                        AND ("memberUserId" IS NULL OR "memberUserId" = $4)"#
                    );
                    let params: [&dyn Param; 4] = [&given.files, space, id, member];
                    tx.rows(&sql, &params).await?
                }
                // Files from before they were kept for a group are still those of its bots.
                Place::Group { id, bots } => {
                    let sql = format!(
                        r#"{columns} AND "memberUserId" IS NULL
                        AND ("groupId" = $3 OR "groupId" IS NULL AND "botId" = ANY($4))"#
                    );
                    let params: [&dyn Param; 4] = [&given.files, space, id, bots];
                    tx.rows(&sql, &params).await?
                }
            };
            files = in_order(&given.files, &rows, |row| {
                Ok(File {
                    id: row.try_get(0)?,
                    name: row.try_get(1)?,
                    kind: row.try_get(2)?,
                    size: row.try_get(3)?,
                })
            })?;
        }
        let apps = match given.apps.is_empty() {
            true => Vec::new(),
            false => apps(call, tx, &given.apps).await?,
        };
        Ok(Self { files, apps })
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn has_image(&self, id: &str) -> bool {
        let mut files = self.files.iter();
        files.any(|file| file.id == id && is_image(&file.kind))
    }

    /// The blocks a message shows them with. Pictures can be sent as mere files.
    pub fn blocks(&self, as_files: bool) -> impl Iterator<Item = Value> {
        self.files.iter().map(move |file| {
            let is_image = is_image(&file.kind) && !as_files;
            let size = (!is_image).then_some(file.size);
            let block = present([
                ("kind", if is_image { "image" } else { "file" }.into()),
                ("artifactId", file.id.as_str().into()),
                ("mimeType", file.kind.as_str().into()),
                ("name", file.name.as_str().into()),
                ("size", size.map_or(Value::Undefined, Value::from)),
            ]);
            block.into()
        })
    }

    /// What the bot is told of the message.
    pub fn prompt(&self, text: &str) -> String {
        let files = self.files.iter().map(|file| attached::File {
            name: &file.name,
            kind: &file.kind,
            size: file.size.into(),
        });
        attached::prompt(text, &files.collect::<Vec<_>>(), &self.apps)
    }
}

/// The names of connected apps the member may use.
async fn apps(call: &Call, tx: &Transaction, ids: &[String]) -> Result<Vec<String>, Error> {
    let shared = item_in("app", "$2", "$3");
    let sql = format!(
        r#"SELECT app."id", app."displayName" FROM "connections" AS app
        WHERE app."id" = ANY($1) AND app."status" = 'connected'
            AND (app."spaceId" = $2 AND app."userId" = $3 OR {shared})"#
    );
    let params: [&dyn Param; 3] = [&ids, &call.actor.space_id, &call.actor.user_id];
    let rows = tx.rows(&sql, &params).await?;
    in_order(ids, &rows, |row| Ok(row.try_get(1)?))
}
