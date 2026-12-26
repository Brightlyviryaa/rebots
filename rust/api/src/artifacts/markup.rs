//! A copy of a picture with a member's marks drawn on it. Mirrors
//! `apps/api/src/content/artifact-markup.ts`.

use rakazo_core::attachments::is_image;
use rakazo_core::failure::Failure;
use rakazo_core::js::prefix;
use rakazo_core::sealed::digest;
use rakazo_images::markup::{Mark, Refusal, marked, weight};
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;

use super::{Artifact, Named, Stored, Upload, begin, find, invalid, keep};
use crate::bots::chat_moved;
use crate::rpc::Call;
use crate::rpc::error::Error;

const AT_ONCE: usize = 4;
/// The memory that the pixels of all pictures being marked up may take, in MiB. A larger picture is
/// marked up alone.
const ROOM: u32 = 256;
const MIB: u64 = 1024 * 1024;
const NAME_MAX: usize = 255;

/// Whose turn it is, as a picture takes far more memory while it is drawn on than it is large.
pub struct Markups {
    turns: Semaphore,
    room: Semaphore,
}

impl Default for Markups {
    fn default() -> Self {
        Self {
            turns: Semaphore::new(AT_ONCE),
            room: Semaphore::const_new(ROOM as usize),
        }
    }
}

struct Copied {
    bytes: Vec<u8>,
    kind: &'static str,
    hash: String,
}

fn refused(refusal: Refusal) -> Error {
    match refusal {
        Refusal::Given(words) => invalid(words),
        Refusal::Failed(failure) => failure.into(),
    }
}

async fn copied(call: &Call, picture: &Artifact, marks: Vec<Mark>) -> Result<Copied, Error> {
    let markups = &call.services.markups;
    let ended = |_| Failure::new("The server is stopping");
    // The picture is read once it is its turn, so those that wait hold none.
    let _turn = markups.turns.acquire().await.map_err(ended)?;
    let bytes = picture.open(call).await?.all().await?;
    let failed = |error| Failure::of(&error);
    let weighed = spawn_blocking(move || weight(&bytes).map(|weight| (bytes, weight)));
    let (bytes, taken) = weighed.await.map_err(failed)?.map_err(refused)?;
    let taken = u32::try_from(taken.div_ceil(MIB)).unwrap_or(ROOM).min(ROOM);
    let _room = markups.room.acquire_many(taken).await.map_err(ended)?;
    let most = call.services.site.upload_bytes;
    let drawn = spawn_blocking(move || {
        let copy = marked(&bytes, &marks, most)?;
        let hash = digest(&copy.bytes);
        Ok(Copied {
            hash,
            bytes: copy.bytes,
            kind: copy.kind,
        })
    });
    let drawn = drawn.await.map_err(failed)?;
    drawn.map_err(refused)
}

/// Keeps the copy as a file of its own. Another try finds the one that the first try made.
pub async fn mark_up(
    call: &Call,
    upload: &Upload<'_>,
    picture: &str,
    marks: Vec<Mark>,
) -> Result<Artifact, Error> {
    let begun = begin(call, upload).await?;
    if let Some(file) = begun.earlier {
        return Ok(file);
    }
    // The picture and its copy go in one message.
    if call.services.site.attachments < 2 {
        return Err(invalid(
            "This deployment allows one attachment per message.",
        ));
    }
    let named = upload.group.map_or(Named::Bot(upload.bot), Named::Group);
    let picture = find(call, picture, named).await?;
    // What is from a private chat must not get into a shared one when the bot switched.
    if picture.member.is_some() && picture.member != begun.member {
        return Err(chat_moved());
    }
    if !is_image(&picture.kind) {
        return Err(invalid("Only a picture can be marked up."));
    }
    let copy = copied(call, &picture, marks).await?;
    let extension = match copy.kind {
        "image/png" => ".png",
        "image/webp" => ".webp",
        _ => ".jpg",
    };
    let name = picture.name.as_str();
    let stem = match name.rfind('.').map(|dot| name.split_at(dot)) {
        Some((stem, extension)) if extension.len() > 1 => stem,
        _ => name,
    };
    let stem = if stem.is_empty() { "picture" } else { stem };
    let suffix = format!("-marked{extension}");
    let name = format!("{}{suffix}", prefix(stem, NAME_MAX - suffix.len()));
    let files = &call.services.files;
    let stored = Stored {
        key: files.put(&call.actor.space_id, &copy.bytes).await?,
        kind: copy.kind,
        size: copy.bytes.len(),
        hash: copy.hash,
    };
    drop(copy.bytes);
    let upload = Upload {
        name: &name,
        ..*upload
    };
    let kept = keep(call, &upload, begun.member.as_deref(), stored).await?;
    Ok(kept.file)
}
