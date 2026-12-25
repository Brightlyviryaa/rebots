//! The kinds of files people may add. Mirrors `packages/contracts/src/threads/attachments.ts` and
//! `packages/core/src/messages/attachments.ts`.

use crate::js::prefix;

const NAME_MAX: usize = 255;
const IMAGES: [&str; 4] = ["image/jpeg", "image/png", "image/webp", "image/gif"];
/// A picture a reply kept so that its later turns see it again.
const SCREENSHOT: &str = ";profile=step-screenshot";

const FILES: [&str; 13] = [
    "video/mp4",
    "video/quicktime",
    "video/3gpp",
    "image/heic",
    "image/heif",
    "application/pdf",
    "application/epub+zip",
    "text/plain",
    "text/markdown",
    "text/csv",
    "application/vnd.ms-excel",
    "text/html",
    "application/json",
];
/// Files whose type is told by their name when the client does not know it.
const TOLD_BY_NAME: [(&str, &str); 7] = [
    (".mp3", "audio/mpeg"),
    (".wav", "audio/wav"),
    (".ogg", "audio/ogg"),
    (".m4a", "audio/mp4"),
    (".zip", "application/zip"),
    (".rar", "application/vnd.rar"),
    (".7z", "application/x-7z-compressed"),
];
/// The formats without macros. A file of one is saved under its own extension only.
const OFFICE: [(&str, &str); 3] = [
    (
        ".xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (
        ".docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (
        ".pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
];

/// What some clients call these types.
fn alias(reported: &str) -> Option<&'static str> {
    Some(match reported {
        "application/x-zip-compressed" | "application/x-zip" | "multipart/x-zip" => {
            "application/zip"
        }
        "application/x-rar-compressed" | "application/x-rar" | "application/rar" => {
            "application/vnd.rar"
        }
        "application/x-7z" => "application/x-7z-compressed",
        "audio/mp3" => "audio/mpeg",
        "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "audio/wav",
        "audio/x-m4a" => "audio/mp4",
        _ => return None,
    })
}

/// The type a file is kept as, unless people may not add files like it.
pub fn kept_type(name: &str, reported: &str) -> Option<&'static str> {
    let known = || {
        let told = TOLD_BY_NAME.iter().chain(&OFFICE).map(|(_, own)| own);
        let mut all = IMAGES.iter().chain(&FILES).chain(told);
        all.find(|own| **own == reported).copied()
    };
    let by_name = || {
        let extension = name.get(name.rfind('.')?..)?.to_lowercase();
        let mut told = TOLD_BY_NAME.iter();
        told.find(|(own, _)| *own == extension).map(|(_, own)| *own)
    };
    alias(reported).or_else(known).or_else(by_name)
}

/// The name a file is stored and downloaded under. An Office file ends in its type's own
/// extension, so one accepted as a Word document is never opened as one with macros.
pub fn stored_name(name: &str, kind: &str) -> String {
    let office = OFFICE.iter().find(|(_, own)| *own == kind);
    let Some((extension, _)) = office.filter(|(own, _)| !name.to_lowercase().ends_with(own)) else {
        return name.to_owned();
    };
    let stem = name.rfind('.').filter(|dot| *dot > 0);
    let stem = stem.and_then(|dot| name.get(..dot)).unwrap_or(name);
    format!("{}{extension}", prefix(stem, NAME_MAX - extension.len()))
}

/// Whether a model can be shown the file.
pub fn is_image(kind: &str) -> bool {
    IMAGES.contains(&kind)
}

pub fn is_screenshot(kind: &str) -> bool {
    kind.ends_with(SCREENSHOT)
}
