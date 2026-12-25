//! Keeps routines using a skill that gets another name.

use std::collections::HashMap;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::{js, skills};
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{Skill, WITHOUT_CONTENT, available, builtins_for, merged};
use crate::auth::session::Actor;
use crate::rpc::error::Error;

/// Whose routines can use the skill.
pub enum Reach<'a> {
    Organization(&'a str),
    /// The routines of its owner, in these Spaces only or in all of them.
    Owner(&'a str, Option<&'a [String]>),
}

/// The names of a routine's skills in the order they are looked up in, with their ids.
type Names = Vec<(String, String)>;

/// The ids of the skills a prompt mentions, in its order.
fn used<'a>(prompt: &str, names: &'a Names) -> Vec<Option<&'a str>> {
    let mentioned = skills::mentioned(prompt, names.iter().map(|(name, _)| name.as_str()));
    let used = mentioned.into_iter().map(|name| id(names, name));
    used.collect()
}

fn id<'a>(names: &'a Names, name: &str) -> Option<&'a str> {
    let (_, id) = skills::find(names, name, |(name, _)| name)?;
    Some(id)
}

/// What the owner of a routine can use, before the change and after it. Nothing when they do not
/// have the skill, or use another one by that name.
async fn catalogs(
    db: &impl Queries,
    owner: &Actor,
    skill: &str,
    from: &str,
) -> Result<Option<(Names, Names)>, Error> {
    let names = |skills: Vec<Skill>| -> Names {
        let skills = skills.into_iter();
        skills.map(|skill| (skill.name, skill.id)).collect()
    };
    let own = names(available(db, owner, WITHOUT_CONTENT, None).await?);
    let mut before = own.clone();
    let Some((name, _)) = before.iter_mut().find(|(_, id)| id == skill) else {
        return Ok(None);
    };
    from.clone_into(name);
    let builtins = names(builtins_for(db, &owner.user_id).await?);
    let with_builtins = |own| merged(builtins.clone(), own, |(name, _)| name);
    let before = with_builtins(before);
    let uses_it = id(&before, from) == Some(skill);
    Ok(uses_it.then(|| (before, with_builtins(own))))
}

/// Changes the prompts that mention the skill, and gives the Spaces of their routines. `db` reads
/// every Space, and the skill has its new name there already.
pub async fn in_routines(
    db: &impl Queries,
    reach: Reach<'_>,
    skill: &str,
    from: &str,
    to: &str,
) -> Result<Vec<String>, Error> {
    if from.to_lowercase() == to.to_lowercase() {
        return Ok(Vec::new());
    }
    let mention = format!("%@{}%", js::trim(from));
    let columns = r#"SELECT routine."id", routine."spaceId", routine."userId", routine."prompt"
        FROM "routines" AS routine WHERE routine."prompt" ILIKE $1"#;
    let rows = match reach {
        Reach::Organization(organization) => {
            let sql = format!(
                r#"{columns} AND EXISTS (SELECT 1 FROM "spaces" WHERE "id" = routine."spaceId" AND "organizationId" = $2)"#
            );
            db.rows(&sql, &[&mention, &organization]).await?
        }
        Reach::Owner(user, spaces) => {
            let sql = format!(
                r#"{columns} AND routine."userId" = $2 AND ($3::text[] IS NULL OR routine."spaceId" = ANY($3))"#
            );
            let spaces = spaces.map(<[String]>::to_vec);
            let params: [&dyn Param; 3] = [&mention, &user, &spaces];
            db.rows(&sql, &params).await?
        }
    };
    let mut known = HashMap::new();
    let mut changed: Vec<String> = Vec::new();
    for row in &rows {
        let id: String = row.try_get(0)?;
        let owner = Actor {
            space_id: row.try_get(1)?,
            user_id: row.try_get(2)?,
        };
        let prompt: String = row.try_get(3)?;
        let key = (owner.user_id.clone(), owner.space_id.clone());
        if !known.contains_key(&key) {
            let catalogs = catalogs(db, &owner, skill, from).await?;
            known.insert(key.clone(), catalogs);
        }
        let Some(Some((before, after))) = known.get(&key) else {
            continue;
        };
        let kept = before.iter().map(|(name, _)| skills::key(name));
        let renames = kept.filter(|name| *name != skills::key(from));
        let mut renames: Vec<_> = renames.map(|name| (name.clone(), name)).collect();
        renames.push((skills::key(from), to.to_owned()));
        let renamed = skills::rename(&prompt, &renames);
        if renamed == prompt {
            continue;
        }
        if used(&prompt, before) != used(&renamed, after) {
            let message = "That name would change which skills a routine uses.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        // A prompt edited since it was read stays as it is.
        let sql = r#"UPDATE "routines" SET "prompt" = $3, "updatedAt" = $4
            WHERE "id" = $1 AND "prompt" = $2"#;
        let params: [&dyn Param; 4] = [&id, &prompt, &renamed, &Timestamp::now()];
        if db.execute(sql, &params).await? > 0 && !changed.contains(&owner.space_id) {
            changed.push(owner.space_id);
        }
    }
    Ok(changed)
}
