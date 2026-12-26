//! What a bot is told by the skills made of a plugin's agents and commands. Mirrors the texts in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

pub fn helper(name: &str, instructions: &str) -> String {
    format!(
        "Run this as a helper: call run_subagent with name \"{name}\", the task to do, and everything below as its instructions.\n\n{instructions}"
    )
}

/// A command that uses what the user wrote after its name.
pub fn command(name: &str, text: &str) -> Option<String> {
    let uses = text.contains("$ARGUMENTS");
    uses.then(|| format!("$ARGUMENTS is whatever the user wrote after /{name}.\n\n{text}"))
}
