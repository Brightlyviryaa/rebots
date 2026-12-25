//! The hidden prompt with which a new bot greets its maker. Mirrors `botIntroPrompt` in
//! `apps/api/src/bots/hidden-turns.prompt.ts`.

use rakazo_core::js::{json_text, prefix, trim};

const REASON_MAX: usize = 300;
const OPTIONS: &str = "two to four short, concrete task options grounded in what you know about them and anything your profile already says — avoid vague slogans or stock lists";
const UPDATES: &str = r#"Once you know what you are for, use update_bot to set what is already clear: a one-line description of what you do, your instructions on how you do it, and a short name if yours is still a placeholder like "New Bot". Leave anything vague unset to fill in later as the work becomes clearer, and otherwise keep your name and look."#;

/// What someone said when they signed up.
#[derive(Default)]
pub struct Survey {
    pub usage: Option<String>,
    pub team_size: Option<String>,
    pub reason: Option<String>,
}

impl Survey {
    fn reason(&self) -> Option<&str> {
        let reason = self.reason.as_deref().map(trim);
        reason.filter(|reason| !reason.is_empty())
    }

    fn lines(&self) -> Vec<String> {
        let team = self.team_size.as_deref().map(trim);
        let team = team.filter(|team| !team.is_empty());
        let team = team.map_or(String::new(), |team| format!(" (team of {team})"));
        let usage = match self.usage.as_deref() {
            Some("personal") => Some("They signed up for personal use.".to_owned()),
            Some("work") => Some(format!("They signed up for work{team}.")),
            Some("both") => Some(format!("They signed up for personal and work use{team}.")),
            _ => None,
        };
        let reason = self.reason().map(|reason| {
            let reason = json_text(&prefix(reason, REASON_MAX));
            format!("They said they signed up to: {reason}.")
        });
        usage.into_iter().chain(reason).collect()
    }
}

/// It names only the tools the bot still has.
pub fn prompt(user: &str, space: Option<&str>, disabled: &[String], survey: &Survey) -> String {
    let has = |tool: &str| !disabled.iter().any(|name| name == tool);
    let mut facts = vec!["You were just created.".to_owned()];
    if !user.is_empty() {
        facts.push(format!("{user} made you."));
    }
    if let Some(space) = space {
        facts.push(format!(r#"Their team space is called "{space}"."#));
    }
    facts.extend(survey.lines());
    let by_name = if user.is_empty() {
        ""
    } else {
        " by first name"
    };
    // The greeting goes in the question itself, so the card stands on its own.
    let greeting = if has("ask_user") {
        format!(
            "Call ask_user right away, with no text before it. Its question greets them{by_name} in a few words and asks what they want you for (or, if your profile already makes that clear, what to tackle first), with {OPTIONS}. They can also type their own answer."
        )
    } else {
        format!(
            "Greet them{by_name} in a few words and ask in one sentence what they want you for (or, if your profile already makes that clear, what to tackle first), suggesting {OPTIONS}."
        )
    };
    let mut lines = vec![facts.join(" "), greeting];
    if survey.reason().is_some() {
        lines.push(
            "Build directly on what they said they signed up for instead of asking from scratch."
                .into(),
        );
    }
    if has("update_bot") {
        lines.push(UPDATES.into());
    }
    lines.push("Wait for their reply before starting work — then get started, asking one follow-up only if you cannot start without it.".into());
    lines.join("\n")
}
