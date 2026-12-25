//! The files members and bots keep, on this server's disk. Mirrors
//! `packages/adapters/src/storage/artifacts.ts`. They are read and written piece by piece, so a
//! large one never sits in memory whole unless its caller asks for that.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use hyper::body::Bytes;
use rakazo_core::failure::Failure;
use rakazo_core::logging::error_code;
use rakazo_db::content::artifact::{Opener, Sealer, is_sealed};
use rakazo_db::content::keys::KeyRing;
use rustix::fs::OFlags;
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const CHUNK: usize = 64 * 1024;
const NO_LINKS: i32 = OFlags::NOFOLLOW.bits().cast_signed();

pub struct Files {
    root: PathBuf,
    keys: KeyRing,
}

/// The failure as Node words it, which names the file.
fn failed(error: &std::io::Error, action: &str, path: &Path) -> Failure {
    let code = error_code(error);
    let text = error.to_string();
    let text = text
        .split(" (os error")
        .next()
        .unwrap_or_default()
        .to_lowercase();
    Failure::new(format!("{code}: {text}, {action} '{}'", path.display())).with_code(code)
}

impl Files {
    pub fn new(data: &Path, keys: KeyRing) -> Self {
        let root = data.join("artifacts");
        Self { root, keys }
    }

    /// Where a file of the Space is. Refuses a name that could lead anywhere else.
    fn place(&self, space: &str, id: &str) -> Result<PathBuf, Failure> {
        let known = Uuid::parse_str(id).is_ok_and(|known| known.to_string() == id)
            && !matches!(space, "" | "." | "..")
            && !space.contains(['/', '\\', ':', '\0']);
        if known {
            Ok(self.root.join(space).join(id))
        } else {
            Err(Failure::new("Invalid local artifact location"))
        }
    }

    /// Begins a new file.
    pub async fn write(&self, space: &str) -> Result<Writing, Failure> {
        let id = Uuid::new_v4().to_string();
        let path = self.place(space, &id)?;
        let folder = self.root.join(space);
        let made = tokio::fs::create_dir_all(&folder).await;
        made.map_err(|error| failed(&error, "mkdir", &folder))?;
        let sealing = match self.keys.encrypts() {
            true => Some(Sealer::new(self.keys.current(space).await?, &id)?),
            false => None,
        };
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        let file = options.open(&path).await;
        let mut writing = Writing {
            file: file.map_err(|error| failed(&error, "open", &path))?,
            unfinished: Unfinished(Some(path)),
            sealer: None,
            id,
        };
        if let Some((sealer, head)) = sealing {
            writing.sealer = Some(sealer);
            writing.file.write_all(&head).await?;
        }
        Ok(writing)
    }

    /// Keeps the whole file and gives its name.
    pub async fn put(&self, space: &str, bytes: &[u8]) -> Result<String, Failure> {
        let mut writing = self.write(space).await?;
        for chunk in bytes.chunks(CHUNK) {
            writing.push(chunk).await?;
        }
        writing.finish().await
    }

    pub async fn open(&self, space: &str, id: &str) -> Result<Reading, Failure> {
        let path = self.place(space, id)?;
        let mut options = OpenOptions::new();
        let file = options.read(true).custom_flags(NO_LINKS).open(&path).await;
        let mut file = file.map_err(|error| failed(&error, "open", &path))?;
        let held = read(&mut file).await?;
        let opener = is_sealed(&held).then(|| Opener::new(self.keys.clone(), space, id));
        Ok(Reading {
            file: Some(file),
            held,
            opener,
        })
    }

    /// Deletes a file. One that is gone already is fine.
    pub async fn remove(&self, space: &str, id: &str) -> Result<(), Failure> {
        let path = self.place(space, id)?;
        match tokio::fs::remove_file(&path).await {
            Err(error)
                if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                Err(failed(&error, "unlink", &path))
            }
            _ => Ok(()),
        }
    }
}

/// Deletes the file unless it was finished, however its writing ended.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A file being written. Dropped without `finish`, nothing of it stays.
pub struct Writing {
    id: String,
    file: File,
    sealer: Option<Sealer>,
    unfinished: Unfinished,
}

impl Writing {
    pub async fn push(&mut self, chunk: &[u8]) -> Result<(), Failure> {
        let Some(sealer) = &mut self.sealer else {
            return Ok(self.file.write_all(chunk).await?);
        };
        let mut sealed = Vec::new();
        sealer.push(chunk, &mut sealed)?;
        Ok(self.file.write_all(&sealed).await?)
    }

    /// Ends the file and gives its name.
    pub async fn finish(mut self) -> Result<String, Failure> {
        if let Some(sealer) = self.sealer.take() {
            let mut sealed = Vec::new();
            sealer.finish(&mut sealed)?;
            self.file.write_all(&sealed).await?;
        }
        // A write is only known to have worked once the file is flushed.
        self.file.flush().await?;
        self.unfinished.0 = None;
        Ok(self.id)
    }
}

/// A file being read.
pub struct Reading {
    file: Option<File>,
    /// What was read and not given yet. Nothing at the end of the file.
    held: Bytes,
    opener: Option<Opener>,
}

async fn read(file: &mut File) -> Result<Bytes, Failure> {
    let mut chunk = vec![0; CHUNK];
    let length = file.read(&mut chunk).await?;
    chunk.truncate(length);
    Ok(chunk.into())
}

impl Reading {
    /// Text this server makes up when it is asked for.
    pub fn of(text: String) -> Self {
        Self {
            file: None,
            held: text.into(),
            opener: None,
        }
    }

    /// The next piece, or nothing at the end. Only the end proves that a sealed file is complete.
    pub async fn next(&mut self) -> Result<Option<Bytes>, Failure> {
        loop {
            let after = match &mut self.file {
                Some(file) => read(file).await?,
                None => Bytes::new(),
            };
            let piece = std::mem::replace(&mut self.held, after);
            let ended = piece.is_empty();
            let mut opened = Vec::new();
            let given = match &mut self.opener {
                Some(opener) if !ended => {
                    opener.push(&piece, &mut opened).await?;
                    opened.into()
                }
                _ => match self.opener.take() {
                    Some(opener) => {
                        opener.finish(&mut opened)?;
                        opened.into()
                    }
                    None => piece,
                },
            };
            if !given.is_empty() {
                return Ok(Some(given));
            }
            if ended {
                return Ok(None);
            }
        }
    }

    pub async fn all(mut self) -> Result<Vec<u8>, Failure> {
        let mut all = Vec::new();
        while let Some(piece) = self.next().await? {
            all.extend_from_slice(&piece);
        }
        Ok(all)
    }
}
