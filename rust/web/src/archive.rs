//! Keeps recent builds' hashed assets, so a tab still on an earlier deploy finds its chunks.
//! Shares its directory layout with `apps/web/server/asset-archive.ts`, so either server can
//! run against the same volume.

use std::collections::HashSet;
use std::fs::{self, File, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::Value;

const MAX_AGE_MS: f64 = 7.0 * 24.0 * 3_600_000.0;
const MAX_BUILDS: usize = 20;
/// Every start touches the files it serves; a file touched this recently is never pruned, so a
/// prune racing another container's start cannot delete what that container just listed.
const GRACE: Duration = Duration::from_secs(3_600);

struct Build {
    id: String,
    files: Vec<String>,
    started_at: f64,
}

/// The current build stays, and so does each newer-first build replaced within the age limit, up
/// to the count limit.
fn kept_builds(builds: &[Build], current: &str, now: f64) -> HashSet<String> {
    let mut newest_first: Vec<&Build> = builds.iter().collect();
    newest_first.sort_by(|a, b| b.started_at.total_cmp(&a.started_at));
    let mut kept = HashSet::from([current.to_owned()]);
    let mut replaced_at = now;
    for build in newest_first {
        if kept.len() >= MAX_BUILDS {
            break;
        }
        if now - replaced_at <= MAX_AGE_MS {
            kept.insert(build.id.clone());
        }
        replaced_at = build.started_at;
    }
    kept
}

fn read_build(file: &Path, id: String) -> Build {
    let value = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .unwrap_or_default();
    match (
        value.get("files").and_then(Value::as_array),
        value.get("startedAt").and_then(Value::as_f64),
    ) {
        (Some(files), Some(started_at)) => Build {
            id,
            files: files
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            started_at,
        },
        // Unreadable: the oldest possible build, so it is the first to go.
        _ => Build {
            id,
            files: Vec::new(),
            started_at: 0.0,
        },
    }
}

fn write_atomically(target: &Path, write: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let temporary = target.with_file_name(format!(".tmp-{}", uuid::Uuid::new_v4()));
    let written = write(&temporary).and_then(|()| fs::rename(&temporary, target));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn touch(file: &Path, at: SystemTime) -> io::Result<()> {
    File::open(file)?.set_times(FileTimes::new().set_accessed(at).set_modified(at))
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    fs::read_dir(dir)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned()))
        .collect()
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Adds this build to the archive and prunes builds nobody runs any more. Off unless the archive
/// directory exists, which only the container images create.
pub fn archive_assets(
    assets: &Path,
    archive: &Path,
    build_id: &str,
    now: SystemTime,
) -> io::Result<Option<PathBuf>> {
    // The id names a file under the archive, so a malformed one must not reach a path.
    let valid_id = build_id.len() == 14 && build_id.bytes().all(|byte| byte.is_ascii_digit());
    if !valid_id || !archive.exists() {
        return Ok(None);
    }
    let archived = archive.join("assets");
    let builds_dir = archive.join("builds");
    fs::create_dir_all(&archived)?;
    fs::create_dir_all(&builds_dir)?;

    let mut files = Vec::new();
    for entry in fs::read_dir(assets)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            files.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    let now_ms = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let now_ms = u64::try_from(now_ms).unwrap_or(u64::MAX);
    let manifest = serde_json::json!({ "files": files, "startedAt": now_ms }).to_string();
    write_atomically(&builds_dir.join(format!("{build_id}.json")), |temporary| {
        fs::write(temporary, &manifest)
    })?;
    for file in &files {
        let target = archived.join(file);
        // Hashed names: an archived file with the same name has the same content. Touching fails
        // when a racing prune removed it a moment ago; copy it then.
        if touch(&target, now).is_err() {
            write_atomically(&target, |temporary| {
                fs::copy(assets.join(file), temporary)?;
                touch(temporary, now)
            })?;
        }
    }

    let builds: Vec<Build> = names(&builds_dir)?
        .iter()
        .filter_map(|name| {
            let id = name.strip_suffix(".json")?;
            Some(read_build(&builds_dir.join(name), id.to_owned()))
        })
        .collect();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a millisecond clock fits a double"
    )]
    let kept = kept_builds(&builds, build_id, now_ms as f64);
    let needed: HashSet<&str> = builds
        .iter()
        .filter(|build| kept.contains(&build.id))
        .flat_map(|build| build.files.iter().map(String::as_str))
        .collect();
    for build in builds.iter().filter(|build| !kept.contains(&build.id)) {
        remove(&builds_dir.join(format!("{}.json", build.id)))?;
    }
    for name in names(&archived)? {
        let file = archived.join(&name);
        let stale = match fs::metadata(&file).and_then(|stats| stats.modified()) {
            Ok(modified) => now.duration_since(modified).is_ok_and(|age| age > GRACE),
            // Already gone.
            Err(_) => false,
        };
        if stale && !name.starts_with(".tmp-") && !needed.contains(name.as_str()) {
            remove(&file)?;
        }
    }
    Ok(Some(archived))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(86_400);

    #[test]
    fn keeps_a_replaced_build_for_a_week_and_never_leaves_a_shared_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("dist");
        let archive = dir.path().join("asset-archive");
        fs::create_dir_all(&assets).unwrap();
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_790_000_000);
        let deploy = |id: &str, files: &[&str], at: SystemTime| {
            for name in names(&assets).unwrap() {
                fs::remove_file(assets.join(name)).unwrap();
            }
            for file in files {
                fs::write(assets.join(file), file).unwrap();
            }
            archive_assets(&assets, &archive, id, at).unwrap()
        };
        assert!(
            deploy("20260101000000", &["a.js"], start).is_none(),
            "off without the directory"
        );
        fs::create_dir(&archive).unwrap();
        assert!(deploy("../escape", &["a.js"], start).is_none());

        let archived = deploy("20260101000000", &["old.js", "shared.js"], start).unwrap();
        deploy("20260102000000", &["new.js", "shared.js"], start + DAY).unwrap();
        assert!(archived.join("old.js").exists());
        deploy(
            "20260110000000",
            &["newest.js", "shared.js"],
            start + DAY * 9,
        )
        .unwrap();
        let mut left = names(&archived).unwrap();
        left.sort();
        assert_eq!(left, ["new.js", "newest.js", "shared.js"]);
        assert_eq!(names(&archive.join("builds")).unwrap().len(), 2);
    }

    #[test]
    fn keeps_at_most_twenty_builds() {
        let builds: Vec<Build> = (0..30_u32)
            .map(|n| Build {
                id: n.to_string(),
                files: vec![],
                started_at: f64::from(n),
            })
            .collect();
        let kept = kept_builds(&builds, "29", 30.0);
        assert_eq!(kept.len(), MAX_BUILDS);
        assert!(kept.contains("29") && kept.contains("10") && !kept.contains("9"));
    }
}
