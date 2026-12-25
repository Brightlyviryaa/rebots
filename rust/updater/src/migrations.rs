use std::collections::HashSet;

use crate::Updater;

pub const DEPLOYED_MIGRATIONS: &str = "RAKAZO_DEPLOYED_MIGRATIONS";
/// Runs in the release's own image, which has Node.
const LIST: &str = r#"const fs=require("node:fs");process.stdout.write(fs.readdirSync("/app/packages/db/prisma/migrations",{withFileTypes:true}).filter(e=>e.isDirectory()).map(e=>e.name).sort().join(","))"#;

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

impl Updater {
    /// The migrations that every one of these images has. The migration run then holds back a
    /// `-- deferred` drop that a running release still needs. Nothing when one cannot be read.
    pub async fn deployed_migrations(&self, images: &[String]) -> Option<String> {
        let mut shared: Option<Vec<String>> = None;
        for image in images {
            let args = [
                "run",
                "--rm",
                "--pull",
                "never",
                "--network",
                "none",
                "--entrypoint",
                "node",
                image,
                "-e",
                LIST,
            ];
            let listed = self.docker(&args).await;
            let names: Vec<&str> = listed.text().split(',').collect();
            if !listed.ok || !names.iter().all(|name| is_name(name)) {
                return None;
            }
            let own: HashSet<&str> = names.iter().copied().collect();
            shared = Some(match shared {
                Some(mut shared) => {
                    shared.retain(|name| own.contains(name.as_str()));
                    shared
                }
                None => {
                    let mut seen = HashSet::new();
                    let once = names.into_iter().filter(|name| seen.insert(*name));
                    once.map(str::to_owned).collect()
                }
            });
        }
        shared
            .filter(|shared| !shared.is_empty())
            .map(|shared| shared.join(","))
    }
}
