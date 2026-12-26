//! Which parts of a plan are imported.

use std::collections::HashSet;

use rakazo_contract::value::Value;
use rakazo_core::messages::credentials::looks_like_one;

use crate::config::items;
use crate::plan::{Plan, Status, Warning};

/// The ids of what was chosen, in the order given.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub instructions: Vec<String>,
    /// Each with whether it becomes a note of the bot rather than of the Space.
    pub memory: Vec<(String, bool)>,
    pub skills: Vec<String>,
    pub model: bool,
    pub servers: Vec<String>,
    pub routines: Vec<String>,
    pub keys: Vec<String>,
    pub leftovers: Vec<String>,
    pub workspace_files: Vec<String>,
}

impl Selection {
    /// What someone chose.
    pub fn given(chosen: &Value) -> Self {
        let ids = |key: &str| -> Vec<String> {
            let ids = items(chosen, key).iter().filter_map(Value::as_str);
            ids.map(ToOwned::to_owned).collect()
        };
        let memory = items(chosen, "memory").iter().map(|item| {
            let id = item.at("id").as_str().unwrap_or_default();
            (
                id.to_owned(),
                item.at("destination").as_str() == Some("bot"),
            )
        });
        Self {
            instructions: ids("instructions"),
            memory: memory.collect(),
            skills: ids("skills"),
            model: chosen.at("model").is_truthy(),
            servers: ids("mcpServers"),
            routines: ids("routines"),
            keys: ids("apiKeys"),
            leftovers: ids("leftovers"),
            workspace_files: ids("workspaceFiles"),
        }
    }

    /// What is imported unless someone chooses: everything that works, but not what the source wrote
    /// itself, what may hold a key, and skills with code or files. Files of the workspace are taken
    /// only where they are named.
    pub fn usual(plan: &Plan, workspace_files: &[String]) -> Self {
        let has_code = |warnings: &[Warning]| {
            let mut warnings = warnings.iter();
            warnings.any(|warning| matches!(warning, Warning::RunsCode | Warning::BundledFiles))
        };
        let works = |status: &Status, warnings: &[Warning]| {
            !matches!(status, Status::Unsupported(_))
                && !warnings.contains(&Warning::UnsupportedCommand)
        };
        let wanted: HashSet<&str> = workspace_files.iter().map(String::as_str).collect();
        let instructions = plan
            .instructions
            .iter()
            .filter(|item| !item.is_stock && !item.has_key);
        let memory = plan
            .memory
            .iter()
            .filter(|item| !item.is_stock && !item.has_key);
        let skills = plan.skills.iter().filter(|item| {
            !has_code(&item.warnings) && !item.has_key && works(&item.status, &item.warnings)
        });
        let servers = plan
            .servers
            .iter()
            .filter(|item| works(&item.status, &item.warnings));
        let routines = plan
            .routines
            .iter()
            .filter(|item| !looks_like_one(&item.content));
        let files = plan
            .workspace_files
            .iter()
            .filter(|item| wanted.contains(item.id.as_str()));
        Self {
            instructions: instructions.map(|item| item.id.clone()).collect(),
            memory: memory.map(|item| (item.id.clone(), true)).collect(),
            skills: skills.map(|item| item.id.clone()).collect(),
            model: plan
                .model
                .as_ref()
                .is_some_and(|model| model.status == "ready"),
            servers: servers.map(|item| item.id.clone()).collect(),
            routines: routines.map(|item| item.id.clone()).collect(),
            keys: plan.keys.iter().map(|item| item.id.clone()).collect(),
            leftovers: plan.leftovers.iter().map(|item| item.id.clone()).collect(),
            workspace_files: files.map(|item| item.id.clone()).collect(),
        }
    }
}
