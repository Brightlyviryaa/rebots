//! Checks, without changing anything, that a computer's user can use everything in its home before
//! the home is mounted into it. The bot can rename folders while this runs, so it walks open
//! folders instead of paths and never follows a link out of the home.

use std::ffi::{CStr, CString, OsString};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use rakazo_core::failure::Failure;
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, Stat, openat, readlinkat, statat};
use rustix::io::Errno;
use serde_json::Value;

/// Keeps the error far below the 8 KiB the API reads.
const MAX_ENTRY_CHARACTERS: usize = 120;
const WRITABLE_BY_OTHERS: u32 = 0o002;

struct Check<'r> {
    root: &'r str,
    uid: u32,
    gid: u32,
}

struct Folder {
    dir: Dir,
    entry: String,
}

fn failed(error: Errno) -> Failure {
    std::io::Error::from(error).into()
}

fn kind(stat: &Stat) -> FileType {
    FileType::from_raw_mode(stat.st_mode)
}

fn open_folder(at: BorrowedFd, name: &CStr) -> Result<OwnedFd, Errno> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(at, name, flags, Mode::empty())
}

/// Where an open folder is now.
fn place(folder: BorrowedFd) -> Result<PathBuf, Failure> {
    let link = format!("/proc/self/fd/{}", folder.as_raw_fd());
    let place = readlinkat(CWD, link, Vec::new()).map_err(failed)?;
    Ok(PathBuf::from(OsString::from_vec(place.into_bytes())))
}

impl Check<'_> {
    fn allows(&self, stat: &Stat, required: u32) -> bool {
        let shift = if stat.st_uid == self.uid {
            6
        } else if stat.st_gid == self.gid {
            3
        } else {
            0
        };
        (stat.st_mode >> shift) & required == required
    }

    /// The owner's files may be read-only, as git's objects are, unless others can write them.
    fn file_is_usable(&self, stat: &Stat) -> bool {
        self.allows(stat, 0b010)
            || (kind(stat) == FileType::RegularFile
                && stat.st_uid == self.uid
                && self.allows(stat, 0b100)
                && stat.st_mode & WRITABLE_BY_OTHERS == 0)
    }

    /// Go makes the folders of its module cache read-only.
    fn folder_is_usable(&self, stat: &Stat, entry: &str) -> bool {
        self.allows(stat, 0b111)
            || (stat.st_uid == self.uid
                && (entry == "go/pkg/mod" || entry.starts_with("go/pkg/mod/"))
                && stat.st_mode & 0o022 == 0
                && self.allows(stat, 0b101))
    }

    /// `chown` cannot fix what the user already owns. Names of entries come from the bot, so the
    /// command comes first and names only the home, and the entry is shortened and quoted last.
    fn unusable(&self, entry: &str, owner: u32) -> Failure {
        let Self { root, uid, gid } = self;
        let quoted = |text: &str| Value::from(text).to_string();
        let home = quoted(root);
        let fix = if owner == *uid {
            format!("sudo chmod -R u+rwX {home}")
        } else {
            format!("sudo chown -R {uid}:{gid} {home} or use Compose data-init")
        };
        let entry = if entry.is_empty() { "." } else { entry };
        let characters = entry.chars().count();
        let shown = if characters > MAX_ENTRY_CHARACTERS {
            let kept = entry
                .chars()
                .skip(characters + 1 - MAX_ENTRY_CHARACTERS)
                .collect::<String>();
            format!("…{kept}")
        } else {
            entry.to_owned()
        };
        Failure::new(format!(
            "computer home is not usable by uid {uid}; run {fix} (entry {})",
            quoted(&shown)
        ))
    }

    /// A folder that cannot be opened is reported as unusable only when its mode shuts out the
    /// computer's user too, and not just this process.
    fn refused(&self, error: Errno, at: BorrowedFd, name: &CStr, entry: &str) -> Failure {
        if error == Errno::ACCESS
            && let Ok(stat) = statat(at, name, AtFlags::SYMLINK_NOFOLLOW)
            && kind(&stat) == FileType::Directory
            && !self.folder_is_usable(&stat, entry)
        {
            return self.unusable(entry, stat.st_uid);
        }
        failed(error)
    }

    fn stays_inside(&self, folder: BorrowedFd, home: &Path) -> Result<(), Failure> {
        let place = place(folder)?;
        if place.starts_with(home) {
            return Ok(());
        }
        Err(Failure::new(format!(
            "computer home check escaped validated root {}; saw {}",
            home.display(),
            place.display()
        )))
    }

    fn enter(&self, folder: OwnedFd, entry: String, home: &Path) -> Result<Folder, Failure> {
        self.stays_inside(folder.as_fd(), home)?;
        let stat = rustix::fs::fstat(&folder).map_err(failed)?;
        if !self.folder_is_usable(&stat, &entry) {
            return Err(self.unusable(&entry, stat.st_uid));
        }
        let dir = Dir::new(folder).map_err(failed)?;
        Ok(Folder { dir, entry })
    }

    fn open_home(&self) -> Result<OwnedFd, Failure> {
        let root = self.root;
        let missing = || Failure::new(format!("computer home {root} does not exist"));
        let link = || Failure::new(format!("computer home {root} must not be a symbolic link"));
        let other = || Failure::new(format!("computer home {root} must be a directory"));
        let path = CString::new(root).map_err(|_| missing())?;
        let stat = statat(CWD, &path, AtFlags::SYMLINK_NOFOLLOW).map_err(|error| match error {
            Errno::NOENT => missing(),
            error => failed(error),
        })?;
        match kind(&stat) {
            FileType::Symlink => return Err(link()),
            FileType::Directory => {}
            _ => return Err(other()),
        }
        open_folder(CWD, &path).map_err(|error| match error {
            Errno::NOENT => missing(),
            Errno::LOOP => link(),
            Errno::NOTDIR => other(),
            error => self.refused(error, CWD, &path, ""),
        })
    }

    fn walk(&self) -> Result<(), Failure> {
        let root = self.open_home()?;
        let home = place(root.as_fd())?;
        // Every folder from the home down to the current one, so depth costs no stack.
        let mut open = vec![self.enter(root, String::new(), &home)?];
        while let Some(folder) = open.last_mut() {
            let Some(child) = folder.dir.read() else {
                self.stays_inside(folder.dir.fd().map_err(failed)?, &home)?;
                open.pop();
                continue;
            };
            let child = child.map_err(failed)?;
            let name = child.file_name();
            if name == c"." || name == c".." {
                continue;
            }
            let shown = name.to_string_lossy();
            let entry = match folder.entry.as_str() {
                "" => shown.into_owned(),
                parent => format!("{parent}/{shown}"),
            };
            let at = folder.dir.fd().map_err(failed)?;
            match open_folder(at, name) {
                Ok(inner) => {
                    let inner = self.enter(inner, entry, &home)?;
                    open.push(inner);
                    continue;
                }
                Err(Errno::NOENT | Errno::LOOP | Errno::NOTDIR) => {}
                Err(error) => return Err(self.refused(error, at, name, &entry)),
            }
            let stat = match statat(at, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(stat) => stat,
                Err(Errno::NOENT) => continue,
                Err(error) => return Err(failed(error)),
            };
            match kind(&stat) {
                FileType::Symlink => {}
                FileType::Directory => {
                    return Err(Failure::new(format!(
                        "computer home {} changed during validation; retry the request",
                        self.root
                    )));
                }
                _ if self.file_is_usable(&stat) => {}
                _ => return Err(self.unusable(&entry, stat.st_uid)),
            }
        }
        Ok(())
    }
}

pub async fn check(root: String, uid: u32, gid: u32) -> Result<(), Failure> {
    let walk = tokio::task::spawn_blocking(move || {
        let root = &root;
        Check { root, uid, gid }.walk()
    });
    walk.await
        .unwrap_or_else(|_| Err(Failure::new("the computer home check stopped")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{Permissions, create_dir_all, set_permissions, write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn finds_what_the_user_cannot_use() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().to_str().unwrap().to_owned();
        let uid = home.path().metadata().unwrap().uid();
        let gid = home.path().metadata().unwrap().gid();
        let check = |uid| Check {
            root: &root,
            uid,
            gid,
        };
        let said = |uid| check(uid).walk().unwrap_err().message;
        let path = |entry: &str| home.path().join(entry);
        let mode = |entry: &str, mode| set_permissions(path(entry), Permissions::from_mode(mode));
        create_dir_all(path("a/b/c")).unwrap();
        create_dir_all(path("go/pkg/mod/x")).unwrap();
        write(path("a/b/object"), "").unwrap();
        mode("a/b/object", 0o444).unwrap();
        mode("go/pkg/mod/x", 0o555).unwrap();
        symlink("/etc", path("a/link")).unwrap();
        symlink("/nowhere", path("a/dangling")).unwrap();
        check(uid).walk().unwrap();
        mode("a/b/object", 0o446).unwrap();
        assert_eq!(
            said(uid),
            format!(
                "computer home is not usable by uid {uid}; run sudo chmod -R u+rwX \"{root}\" (entry \"a/b/object\")"
            )
        );
        mode("a/b/object", 0o644).unwrap();
        mode("a/b/c", 0o555).unwrap();
        assert!(said(uid).ends_with("(entry \"a/b/c\")"));
        mode("a/b/c", 0o755).unwrap();
        assert!(said(uid + 1).contains(&format!("sudo chown -R {}:{gid}", uid + 1)));
        let link = path("home-link");
        symlink(path("a"), &link).unwrap();
        let link = link.to_str().unwrap();
        let through = Check {
            root: link,
            uid,
            gid,
        };
        assert!(
            through
                .walk()
                .unwrap_err()
                .message
                .ends_with("symbolic link")
        );
    }

    #[test]
    fn notices_a_folder_moved_out_of_the_home() {
        let home = tempfile::tempdir().unwrap();
        let away = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("a")).unwrap();
        let folder: OwnedFd = std::fs::File::open(home.path().join("a")).unwrap().into();
        let root = home.path().to_str().unwrap();
        let check = Check {
            root,
            uid: 0,
            gid: 0,
        };
        check.stays_inside(folder.as_fd(), home.path()).unwrap();
        std::fs::rename(home.path().join("a"), away.path().join("a")).unwrap();
        assert!(check.stays_inside(folder.as_fd(), home.path()).is_err());
    }
}
