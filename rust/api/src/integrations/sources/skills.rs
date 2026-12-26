//! Finds skills that people share. Mirrors `apps/api/src/integrations/skill-directory.ts`.

use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use url::Url;

use super::directory::{Directory, short};
use crate::rpc::Call;
use crate::rpc::error::Error;

const DIRECTORY: Directory = Directory {
    name: "Skill directory",
    most: 12,
    most_bytes: 512_000,
};

struct Skill {
    id: String,
    name: String,
    repository: String,
    installs: f64,
}

/// An `owner/name` as GitHub has them.
fn is_repository(text: &str) -> bool {
    let is_name = |name: &str| {
        let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte);
        !name.is_empty() && name.bytes().all(fits)
    };
    let names = text.split_once('/');
    names.is_some_and(|(owner, name)| is_name(owner) && is_name(name)) && !text.contains("..")
}

fn read(found: &Value) -> Option<Skill> {
    let repository = trim(found.at("source").as_str()?);
    let installs = found.at("installs").as_number().unwrap_or_default();
    is_repository(repository).then_some(())?;
    Some(Skill {
        id: short(found.at("id"), 200).unwrap_or_else(|| repository.to_owned()),
        name: short(found.at("name"), 120)?,
        repository: repository.to_owned(),
        installs: if installs.is_finite() {
            installs.floor().max(0.0)
        } else {
            0.0
        },
    })
}

/// The skills that fit a query, one for each repository: the one that most people use.
pub async fn search(call: &Call, query: &str) -> Result<Value, Error> {
    let url = Url::parse("https://skills.sh/api/search").map_err(|_| DIRECTORY.invalid())?;
    let answer = DIRECTORY.search(call, url, trim(query)).await?;
    let found = answer.at("skills").as_array();
    let found = found.ok_or_else(|| DIRECTORY.invalid())?;
    let mut skills: IndexMap<String, Skill> = IndexMap::new();
    for skill in found.iter().filter_map(read) {
        let key = skill.repository.to_ascii_lowercase();
        let known = skills.get(&key);
        if known.is_none_or(|known| skill.installs > known.installs) {
            skills.insert(key, skill);
        }
    }
    let shown = skills.into_iter().take(DIRECTORY.most).map(|(key, skill)| {
        let shown = Object::from_iter([
            ("id", Value::from(skill.id)),
            ("name", skill.name.into()),
            ("source", format!("https://github.com/{key}").into()),
            ("repository", skill.repository.into()),
            ("installs", skill.installs.into()),
        ]);
        shown.into()
    });
    let shown: Vec<Value> = shown.collect();
    Ok(Object::from_iter([("results", Value::from(shown))]).into())
}
