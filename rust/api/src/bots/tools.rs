//! The built-in tools turned off for a bot. Mirrors `packages/contracts/src/bots/builtin-tools.ts`.

use std::collections::HashSet;

use indexmap::IndexSet;
use rakazo_contract::Contract;
use rakazo_core::js::trim;

/// The name a tool goes by now.
fn current(name: &str) -> &str {
    match trim(name) {
        "service_search" => "service_call",
        "skill_create" | "skill_update" => "skill_manage",
        "handoff_to_bot" | "post_to_group" => "message_group",
        name => name,
    }
}

/// A stored list by the names tools go by now. Ones this release does not know are kept.
pub fn stored<'a>(names: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let names = names.into_iter().map(|name| current(name));
    let names: IndexSet<_> = names.filter(|name| !name.is_empty()).collect();
    names.into_iter().map(str::to_owned).collect()
}

/// Whether this release has the tool. Turning off the archive still guards notes from before it
/// was dropped.
fn known(contract: &Contract, name: &str) -> bool {
    name == "read_memory_archive" || contract.shape("tool/name", &name.into()).is_ok()
}

/// Whether both lists turn off the same tools of this release.
pub fn same(contract: &Contract, one: &[String], other: &[String]) -> bool {
    let known = |names: &[String]| {
        let names = stored(names).into_iter();
        names
            .filter(|name| known(contract, name))
            .collect::<HashSet<_>>()
    };
    known(one) == known(other)
}

/// The list to save in place of `existing`. Tools this release does not know stay off unless the
/// one who saves saw them in what they `expected`.
pub fn merged(
    contract: &Contract,
    next: Vec<String>,
    existing: &[String],
    expected: Option<&[String]>,
) -> Vec<String> {
    let Some(expected) = expected else {
        return stored(&next);
    };
    let seen = stored(expected);
    let unseen = existing.iter().filter(|name| {
        let name = current(name);
        !known(contract, name) && !seen.iter().any(|seen| seen == name)
    });
    stored(next.iter().chain(unseen))
}
