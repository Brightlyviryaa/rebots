//! The links a page opens from, and turning them on and off. Mirrors the sharing half of
//! `apps/api/src/content/pages.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::sealed::digest;
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use unicode_normalization::UnicodeNormalization;

use super::{access_changed, cancel_requests, sharing, tell};
use crate::config::Site;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

/// What JavaScript's `encodeURIComponent` leaves as it is.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');
const SLUG_MAX: usize = 60;
const UNREAD: &str = "page link token load";

pub fn review(site: &Site, page: &str) -> String {
    site.page(&format!("/review/{}", utf8_percent_encode(page, COMPONENT)))
}

/// Where a member opens the page on its own, or what `then` names of it.
pub fn alone(site: &Site, page: &str, then: &str, space: &str) -> String {
    let [page, space] = [page, space].map(|id| utf8_percent_encode(id, COMPONENT));
    site.page(&format!("/page/{page}{then}?space={space}"))
}

/// The address for anyone with the link: the title in plain letters and then the token.
fn open_to_all(site: &Site, title: &str, token: &str) -> String {
    let plain: String = title.nfkd().collect::<String>().to_lowercase();
    let words = plain.split(|it: char| !it.is_ascii_lowercase() && !it.is_ascii_digit());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    let slug: String = words.join("-").chars().take(SLUG_MAX).collect();
    let slug = slug.trim_end_matches('-');
    let dash = if slug.is_empty() { "" } else { "-" };
    site.page(&format!("/p/{slug}{dash}{token}"))
}

/// How a page is shared now.
pub struct Shared {
    pub id: String,
    pub title: String,
    pub visibility: String,
    pub secret: Option<String>,
}

impl Shared {
    /// The address others open the page at, if they may.
    pub async fn url(&self, call: &Call) -> Result<Option<String>, Failure> {
        let Services { site, sealer, .. } = &*call.services;
        let secret = match (self.visibility.as_str(), &self.secret) {
            ("people", _) => return Ok(Some(review(site, &self.id))),
            ("link", Some(secret)) => secret,
            _ => return Ok(None),
        };
        let sql = r#"SELECT "ciphertext" FROM "secrets" WHERE "id" = $1"#;
        let Some(row) = call.db.first(sql, &[secret]).await? else {
            return Ok(None);
        };
        let sealed = row.try_get(0).map_err(DatabaseError::from)?;
        let token = sealer.open(sealed, secret).await?;
        Ok(Some(open_to_all(site, &self.title, &token)))
    }

    /// The same, or the failure to read it, which only the log hears of.
    pub async fn readable_url(&self, call: &Call) -> Result<Option<String>, ()> {
        self.url(call).await.map_err(|error| {
            call.services.log.error(UNREAD, &error, &[]);
        })
    }
}

pub async fn shared(call: &Call, page: &str) -> Result<Shared, Error> {
    let sql = r#"SELECT "title", "visibility", "shareSecretId" FROM "pages"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
    let actor = &call.actor;
    let row = call
        .db
        .first(sql, &[&page, &actor.space_id, &actor.user_id])
        .await?
        .ok_or(Error::Missing)?;
    Ok(Shared {
        id: page.to_owned(),
        title: row.try_get(0)?,
        visibility: row.try_get(1)?,
        secret: row.try_get(2)?,
    })
}

/// A new link, which starts to work once the page has it.
struct Link {
    secret: String,
    sealed: String,
    token_hash: String,
}

/// Who may open a page from now on.
enum Audience<'a> {
    /// Anyone with the link, unless the page has one already other than `unreadable`.
    Link {
        link: Link,
        unreadable: Option<&'a str>,
    },
    /// Only its owner, or the people it names and those the Space's access lets in.
    Members {
        visibility: &'a str,
        space: Option<&'a str>,
    },
}

/// The page as sharing found it, locked.
struct Current {
    visibility: String,
    secret: Option<String>,
    version: i32,
    space: Option<String>,
    space_first_version: Option<i32>,
}

async fn current(tx: &Transaction, call: &Call, page: &str) -> Result<Current, Error> {
    let sql = r#"SELECT "visibility", "shareSecretId", "currentVersion", "spaceAccess", "spaceFirstVersion"
        FROM "pages" WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 FOR UPDATE"#;
    let actor = &call.actor;
    let row = tx
        .first(sql, &[&page, &actor.space_id, &actor.user_id])
        .await?
        .ok_or(Error::Missing)?;
    Ok(Current {
        visibility: row.try_get(0)?,
        secret: row.try_get(1)?,
        version: row.try_get(2)?,
        space: row.try_get(3)?,
        space_first_version: row.try_get(4)?,
    })
}

/// Everybody whose list of pages changed, or nothing when the page kept the link it had. The page
/// is locked meanwhile, so that changes at once never both win or strand a sealed token.
async fn share(
    call: &Call,
    page: &str,
    audience: Audience<'_>,
) -> Result<Option<Vec<Option<String>>>, Error> {
    let db = call.services.db.system("change sharing on an owned page");
    let tx = db.begin(Options::default()).await?;
    let was = current(&tx, call, page).await?;
    let (visibility, space, link) = match audience {
        Audience::Members { visibility, space } => (visibility, space, None),
        Audience::Link { link, unreadable } => {
            let source = sharing::source(&tx, page, was.version).await?;
            if sharing::connects(&call.services, source.as_deref()) {
                let message = "This page shows your lists, so it can't be open to anyone with the link. Share it with people instead.";
                let refused = ClientError::new(Kind::Conflict, message);
                return Err(refused.with_code("PAGE_LISTS_LINK").into());
            }
            if was.secret.is_some() && was.secret.as_deref() != unreadable {
                return Ok(None);
            }
            let sql = r#"INSERT INTO "secrets" ("id", "userId", "spaceId", "kind", "ciphertext", "createdAt")
                VALUES ($1, $2, $3, 'page_share', $4, $5)"#;
            let actor = &call.actor;
            let params: [&dyn Param; 5] = [
                &link.secret,
                &actor.user_id,
                &actor.space_id,
                &link.sealed,
                &Timestamp::now(),
            ];
            tx.execute(sql, &params).await?;
            ("link", None, Some(link))
        }
    };
    let first = space.map(|_| was.space_first_version.unwrap_or(was.version));
    let (hash, secret) = link.map(|link| (link.token_hash, link.secret)).unzip();
    let sql = r#"UPDATE "pages" SET "visibility" = $2, "spaceAccess" = $3, "spaceFirstVersion" = $4,
        "shareTokenHash" = $5, "shareSecretId" = $6 WHERE "id" = $1"#;
    let params: [&dyn Param; 6] = [&page, &visibility, &space, &first, &hash, &secret];
    tx.execute(sql, &params).await?;
    let mut told: Vec<Option<String>> = Vec::new();
    if was.visibility == "people" && visibility != "people" {
        let sql = r#"SELECT "id", "userId" FROM "page_grants" WHERE "pageId" = $1"#;
        let mut grants: Vec<String> = Vec::new();
        for row in tx.rows(sql, &[&page]).await? {
            grants.push(row.try_get(0)?);
            told.push(row.try_get(1)?);
        }
        cancel_requests(&tx, &grants).await?;
        let sql = r#"DELETE FROM "page_grants" WHERE "pageId" = $1"#;
        tx.execute(sql, &[&page]).await?;
    }
    // Members see the page appear, change or go as it is shared with the Space.
    if space != was.space.as_deref() {
        let sql = r#"SELECT "userId" FROM "space_members" WHERE "spaceId" = $1"#;
        for row in tx.rows(sql, &[&call.actor.space_id]).await? {
            told.push(row.try_get(0)?);
        }
    }
    if let Some(secret) = &was.secret {
        let sql = r#"DELETE FROM "secrets" WHERE "id" = $1"#;
        tx.execute(sql, &[secret]).await?;
    }
    tx.commit().await?;
    Ok(Some(told))
}

fn random<const N: usize>() -> Result<[u8; N], Failure> {
    let mut random = [0; N];
    getrandom::fill(&mut random).map_err(|error| Failure::new(error.to_string()))?;
    Ok(random)
}

/// Stops the page's link, and opens it to the people it names where `visibility` says so.
pub async fn close(
    call: &Call,
    page: &str,
    visibility: &str,
    space: Option<&str>,
) -> Result<Option<String>, Error> {
    shared(call, page).await?;
    let for_people = visibility == "people";
    let space = space.filter(|_| for_people);
    let audience = Audience::Members { visibility, space };
    let told = share(call, page, audience).await?.unwrap_or_default();
    tell(
        call,
        told.into_iter().chain([Some(call.actor.user_id.clone())]),
    );
    access_changed(call);
    Ok(for_people.then(|| review(&call.services.site, page)))
}

/// The page's link. One that was turned off stays dead: the page gets a new token, unless it has
/// a link that works, which its owner can always copy again.
pub async fn open(call: &Call, page: &str) -> Result<String, Error> {
    let now = shared(call, page).await?;
    let mut unreadable = None;
    if now.visibility == "link" {
        match now.readable_url(call).await {
            Ok(Some(url)) => return Ok(url),
            Ok(None) => {}
            Err(()) => unreadable = now.secret.as_deref(),
        }
    }
    let token = URL_SAFE_NO_PAD.encode(random::<32>()?);
    let secret = hex::encode(random::<12>()?);
    let link = Link {
        sealed: call.services.sealer.seal(&token, &secret).await?,
        token_hash: digest(&token),
        secret,
    };
    match share(call, page, Audience::Link { link, unreadable }).await? {
        Some(told) => {
            tell(
                call,
                told.into_iter().chain([Some(call.actor.user_id.clone())]),
            );
            Ok(open_to_all(&call.services.site, &now.title, &token))
        }
        // Another request turned it on meanwhile: both hand out the one link that works.
        None => {
            let latest = shared(call, page).await?;
            let url = latest
                .url(call)
                .await?
                .filter(|_| latest.visibility == "link");
            url.ok_or_else(|| {
                let message = "The page's sharing changed at the same time; try again";
                ClientError::new(Kind::Conflict, message).into()
            })
        }
    }
}
