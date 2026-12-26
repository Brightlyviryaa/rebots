//! What a plugin would add, told by its list of files. Mirrors `classifyPluginFiles` in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

use std::collections::HashMap;

use rakazo_contract::Contract;

use super::github::{
    File, MOST_BYTES, MOST_CATALOG_BYTES, MOST_FILES, MOST_LISTED, MOST_RESOURCES,
    MOST_RESOURCES_BYTES, MOST_SKILLS,
};
use super::parse::Files;
use super::paths::{
    MOST_FILE_BYTES, MOST_RESOURCE_BYTES, SKILL, command, is_agent, is_component,
    is_hidden_manifest, is_manifest, is_resource, is_skill,
};
use super::servers;

#[derive(Clone, Debug, PartialEq)]
pub struct Parts {
    pub has_connector: bool,
    pub skills: u32,
}

impl Parts {
    /// Nothing for what adds nothing.
    pub fn new(servers: usize, skills: usize) -> Option<Self> {
        (servers + skills > 0).then(|| Self {
            has_connector: servers > 0,
            skills: u32::try_from(skills).unwrap_or(u32::MAX),
        })
    }
}

/// How many servers a list of them gives, if all can be connected.
pub fn connects(contract: &Contract, path: &str, list: &str) -> Option<usize> {
    let file = File {
        path: path.into(),
        content: list.into(),
        blob: None,
    };
    let files = Files::from_iter([(path.to_owned(), file)]);
    let mut skipped = Vec::new();
    let servers = servers::collect(contract, &files, false, &mut skipped);
    skipped.is_empty().then_some(servers.len())
}

/// The files with their sizes, and how many servers are in the list of them, tell what would be
/// added. One that could not be installed as a whole adds nothing. `servers` is nothing where some
/// of them could not be connected, which does not matter to skills without a manifest.
pub fn classify(files: &[(&str, usize)], servers: Option<usize>) -> Option<Parts> {
    let paths = || files.iter().map(|(path, _)| *path);
    let bytes = |is_counted: &dyn Fn(&str) -> bool| {
        let counted = files.iter().filter(|(path, _)| is_counted(path));
        counted.map(|(_, size)| *size).sum::<usize>()
    };
    if files.len() > MOST_LISTED {
        return None;
    }
    if !paths().any(is_manifest) {
        if paths().any(is_hidden_manifest) {
            return None;
        }
        if paths().any(is_skill) {
            let is_one = paths().any(|path| path == SKILL);
            let is_chosen = |path: &str| {
                if is_one {
                    path == SKILL
                } else {
                    is_skill(path)
                }
            };
            let chosen = files.iter().filter(|(path, _)| is_chosen(path));
            let chosen: Vec<usize> = chosen.map(|(_, size)| *size).collect();
            let fitting = chosen.iter().filter(|size| **size <= MOST_FILE_BYTES);
            let is_too_much =
                chosen.len() > MOST_SKILLS || fitting.clone().sum::<usize>() > MOST_CATALOG_BYTES;
            return Parts::new(0, fitting.count()).filter(|_| !is_too_much);
        }
    }
    let servers = servers?;
    // What a preview refuses is not offered.
    if paths().filter(|path| is_component(path)).count() > MOST_FILES
        || bytes(&is_component) > MOST_BYTES
    {
        return None;
    }
    let mut folders: HashMap<&str, Vec<(&str, usize)>> = HashMap::new();
    for (path, size) in files {
        let inside = path.strip_prefix("skills/");
        let inside = inside.and_then(|path| path.split_once('/'));
        let inside = inside.filter(|(folder, file)| !folder.is_empty() && !file.is_empty());
        if let Some((folder, file)) = inside {
            folders.entry(folder).or_default().push((file, *size));
        }
    }
    for files in folders.values() {
        let beside = files.iter().filter(|(file, _)| *file != SKILL);
        let is_fitting = beside.clone().count() < files.len()
            && beside.clone().count() <= MOST_RESOURCES
            && beside
                .clone()
                .all(|(file, size)| is_resource(file) && *size <= MOST_RESOURCE_BYTES)
            && beside.map(|(_, size)| *size).sum::<usize>() <= MOST_RESOURCES_BYTES;
        if !is_fitting {
            return None;
        }
    }
    let others = paths().filter(|path| is_agent(path) || command(path).is_some());
    Parts::new(servers, folders.len() + others.count())
}
