//! What the TypeScript side hands over in `generated/`
//! (`infra/sandboxes/supervisor/src/rust-supervisor-fixtures.test.ts`).

use std::sync::LazyLock;

use serde_json::Value;

use crate::computer::items;

#[derive(Default)]
pub struct Computer {
    pub max_display: u32,
    /// Names of applications that all mean the computer's browser.
    pub browsers: Vec<String>,
    pub cache_env: Vec<String>,
    pub context_files: Vec<String>,
}

pub fn computer() -> &'static Computer {
    static COMPUTER: LazyLock<Computer> = LazyLock::new(|| {
        let value: Value =
            serde_json::from_str(include_str!("../generated/computer.json")).unwrap_or_default();
        let list = |pointer| {
            let texts = items(&value, pointer).iter().filter_map(Value::as_str);
            texts.map(str::to_owned).collect()
        };
        let max = value.get("maxDisplay").and_then(Value::as_u64);
        Computer {
            max_display: max.and_then(|max| u32::try_from(max).ok()).unwrap_or(1),
            browsers: list("/browsers"),
            cache_env: list("/cacheEnv"),
            context_files: list("/contextFiles"),
        }
    });
    &COMPUTER
}
