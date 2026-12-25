//! What a page shared with others shows them of the lists it connects to. Mirrors
//! `apps/api/src/content/page-collection-sharing.ts`.

use rakazo_contract::value::Object;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;

use super::{Opened, sources};
use crate::organizations::{Role, role};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

/// Whose lists a page reaches: those its bot could see in the chat it was made in. Readers use the
/// owner's access to exactly what the page declares, and never their own.
pub struct Owner<'a> {
    pub space_id: &'a str,
    pub user_id: &'a str,
    /// Whether it was made in the owner's private chat.
    pub private: bool,
}

impl<'a> From<&'a Opened> for Owner<'a> {
    fn from(page: &'a Opened) -> Self {
        Self {
            space_id: &page.space_id,
            user_id: &page.owner_id,
            private: page.member_id.is_some(),
        }
    }
}

impl Owner<'_> {
    /// Whose private lists it reaches besides the Space's: nobody has an empty id.
    pub fn viewer(&self) -> &str {
        if self.private { self.user_id } else { "" }
    }

    /// The owner's role while they still belong to the Space and their account is active.
    pub async fn role(&self, db: &impl Queries) -> Result<Option<String>, Error> {
        let sql = r#"SELECT member."role" FROM "space_members" AS member
            JOIN "user" AS person ON person."id" = member."userId"
            WHERE member."spaceId" = $1 AND member."userId" = $2 AND person."deactivatedAt" IS NULL"#;
        let row = db.first(sql, &[&self.space_id, &self.user_id]).await?;
        Ok(row.map(|row| row.try_get(0)).transpose()?)
    }

    /// What the share controls say of the lists the page connects to.
    pub async fn lists(&self, call: &Call, source: &str) -> Result<(Vec<String>, bool), Error> {
        let bindings = sources::collections(&call.services.contract, source);
        let ids = ids(&bindings);
        let editable = bindings.values().any(|binding| {
            let allowed = binding.at("allow").as_array();
            allowed.is_some_and(|allowed| !allowed.is_empty())
        });
        if ids.is_empty() {
            return Ok((Vec::new(), editable));
        }
        let sql = r#"SELECT collection."name" FROM unnest($3::text[]) WITH ORDINALITY AS listed("id", place)
            JOIN "collections" AS collection ON collection."id" = listed."id"
            WHERE collection."spaceId" = $1
                AND (collection."memberUserId" IS NULL OR collection."memberUserId" = $2)
            ORDER BY listed.place"#;
        let params: [&dyn rakazo_db::value::Param; 3] = [&self.space_id, &self.viewer(), &ids];
        let rows = call.db.rows(sql, &params).await?;
        let names = rows.iter().map(|row| row.try_get(0));
        Ok((names.collect::<Result<_, _>>()?, editable))
    }
}

/// The lists some bindings name, each once.
fn ids(bindings: &Object) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in bindings
        .values()
        .filter_map(|it| it.at("collection").as_str())
    {
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }
    ids
}

pub fn refused_outside() -> Error {
    let message = "Only an owner of this Space can share its lists with people outside it";
    ClientError::new(Kind::Forbidden, message).into()
}

/// The source of a page's version.
pub async fn source(db: &impl Queries, page: &str, version: i32) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "source" FROM "page_versions" WHERE "pageId" = $1 AND "version" = $2"#;
    let row = db.first(sql, &[&page, &version]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Whether a version connects to any list, which a page anyone can open must not.
pub fn connects(services: &Services, source: Option<&str>) -> bool {
    let source = source.unwrap_or_default();
    !sources::collections(&services.contract, source).is_empty()
}

/// Refuses sharing a Space's own list outside it unless the page's owner owns the Space.
pub async fn require_outside(
    services: &Services,
    db: &impl Queries,
    page: &Opened,
) -> Result<(), Error> {
    let source = source(db, &page.id, page.version)
        .await?
        .unwrap_or_default();
    let ids = ids(&sources::collections(&services.contract, &source));
    if ids.is_empty()
        || Owner::from(page)
            .role(db)
            .await?
            .is_some_and(|it| role(&it) == Role::Owner)
    {
        return Ok(());
    }
    let sql = r#"SELECT 1 FROM "collections"
        WHERE "id" = ANY($1) AND "spaceId" = $2 AND "memberUserId" IS NULL LIMIT 1"#;
    match db.first(sql, &[&ids, &page.space_id]).await? {
        Some(_) => Err(refused_outside()),
        None => Ok(()),
    }
}
