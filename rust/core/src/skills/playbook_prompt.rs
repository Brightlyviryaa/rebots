//! What a skill that a member taught tells the bot. Mirrors
//! `packages/core/src/skills/teach-playbook.prompt.ts` and the prompt in `teach-playbook.ts`.

use super::Playbook;

pub const DEFAULT_APPROVAL: &str = "Do not send messages, spend money, publish content, or delete data without explicit user approval.";
pub const DEFAULT_FAILURE: &str =
    "If a step fails or the expected screen is not visible, stop and ask the user before retrying.";
pub const DEFAULT_STEP: &str =
    "Repeat the demonstrated workflow using the same navigation pattern.";
pub const DEFAULT_WHEN_TO_USE: &str = "When the user asks to repeat the demonstrated task.";
pub const DEFAULT_WHAT_TO_RETURN: &str =
    "A short summary of what was completed and where outputs were saved.";
pub const DEFAULT_CHECK: &str =
    "Confirm the outcome matches the user's goal before reporting success.";

pub fn run(name: &str, playbook: &Playbook) -> String {
    let mut lines = vec![
        format!("Run taught skill: {name}"),
        format!("When to use: {}", playbook.when_to_use),
    ];
    if !playbook.inputs.is_empty() {
        lines.push(format!("Inputs: {}", playbook.inputs.join("; ")));
    }
    lines.push("Steps:".into());
    let steps = playbook.steps.iter().zip(1..);
    lines.extend(steps.map(|(step, number)| format!("{number}. {step}")));
    lines.extend([
        format!("How to check: {}", playbook.check),
        format!("Return: {}", playbook.returns),
        format!("Approval boundaries: {}", playbook.approval),
        format!("Failure handling: {}", playbook.failure),
    ]);
    lines.join("\n")
}
