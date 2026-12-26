//! The session a request presents and the member it acts as. Mirrors
//! `apps/api/src/auth/request-session.ts`, Better Auth's session reading and
//! `requireMembershipStatus` in `packages/db`.

use http::HeaderMap;
use http::header::{AUTHORIZATION, COOKIE};
use rakazo_core::headers::joined;
use rakazo_core::js::trim;
use rakazo_core::secrets::Secret;
use rakazo_db::Database;
use rakazo_db::error::Error;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use super::cookies::{any_named, cookie, decoded, signed};

const DAY_MS: i64 = 86_400_000;
/// How long a session lasts, and how old it gets before its use extends it.
const LASTS_MS: i64 = 7 * DAY_MS;
const EXTENDED_AFTER_MS: i64 = DAY_MS;
/// People who write through a messaging app have no mailbox and never sign in.
const MESSAGING_SUFFIX: &str = "@messaging.invalid";

#[derive(Clone)]
pub struct Actor {
    pub user_id: String,
    pub space_id: String,
}

pub struct Member {
    pub actor: Actor,
    pub session_id: String,
    pub space_paused: bool,
    /// The features this person turned on.
    pub labs: Vec<String>,
}

/// Who sent a request.
pub enum Identity {
    Member(Member),
    /// Nobody this server knows, which is a 401.
    Stranger,
    /// The answer takes a change that is not ported yet, such as extending or ending the session
    /// or choosing the organization it opens. The TypeScript API decides.
    Undecided,
}

/// Whose request it is, whatever Space it acts in.
pub struct Person {
    pub user_id: String,
    session_id: String,
    /// The one the session opens.
    organization: Option<String>,
    labs: Vec<String>,
    /// The session is old enough to be extended by its use.
    due: bool,
}

pub enum Presenter {
    Person(Person),
    Stranger,
    /// As for an identity.
    Undecided,
}

pub struct Sessions {
    secret: Secret,
    /// Cookies get this prefix when the sign-in address is HTTPS.
    prefix: &'static str,
    /// Whether accounts have to be verified before they may sign in.
    verified_only: bool,
}

/// Only the TypeScript API can tell who it is.
struct Unclear;

struct Presented {
    token: String,
    /// The person chose not to stay signed in, so the session is never extended.
    brief: bool,
}

impl Sessions {
    pub fn new(secret: Secret, auth_url: &str, verified_only: bool) -> Self {
        let secure = auth_url.starts_with("https://");
        Self {
            secret,
            prefix: if secure { "__Secure-" } else { "" },
            verified_only,
        }
    }

    fn presented(&self, headers: &HeaderMap) -> Result<Option<Presented>, Unclear> {
        if headers.get_all(COOKIE).iter().count() > 1 {
            return Err(Unclear);
        }
        let cookies = joined(headers, COOKIE).unwrap_or_default();
        let name = |name: &str| format!("{}better-auth.{name}", self.prefix);
        // Left by an older release; the answer has to clear it.
        if any_named(&cookies, &name("session_data")) {
            return Err(Unclear);
        }
        let authorization = joined(headers, AUTHORIZATION);
        let bearer = authorization.as_deref().and_then(|value| {
            let scheme = value.get(..7)?;
            scheme
                .eq_ignore_ascii_case("bearer ")
                .then(|| trim(value.get(7..).unwrap_or_default()))
        });
        let value = match bearer {
            Some(bearer) => {
                let bearer = if bearer.contains('%') {
                    decoded(bearer)
                } else {
                    bearer.to_owned()
                };
                // Better Auth falls back to a cookie sent along with a bearer it does not accept.
                if signed(&bearer, &self.secret).is_none() {
                    return Err(Unclear);
                }
                Some(bearer)
            }
            None => cookie(&cookies, &name("session_token")),
        };
        let token = value
            .as_deref()
            .and_then(|value| signed(value, &self.secret));
        let brief = cookie(&cookies, &name("dont_remember"));
        Ok(token.map(|token| Presented {
            token: token.to_owned(),
            brief: brief.is_some_and(|brief| signed(&brief, &self.secret).is_some()),
        }))
    }

    /// The person who signed in.
    pub async fn person(&self, db: &Database, headers: &HeaderMap) -> Result<Presenter, Error> {
        let presented = match self.presented(headers) {
            Ok(Some(presented)) => presented,
            Ok(None) => return Ok(Presenter::Stranger),
            Err(Unclear) => return Ok(Presenter::Undecided),
        };
        let system = db.system("read the session a request presents");
        let found = system
            .first(
                r#"SELECT session."userId", session."expiresAt", session."activeOrganizationId",
                    person."email", person."emailVerified", person."deactivatedAt" IS NOT NULL,
                    person."labs", session."id"
                FROM "session" JOIN "user" AS person ON person."id" = session."userId"
                WHERE session."token" = $1"#,
                &[&presented.token],
            )
            .await?;
        let Some(row) = found else {
            return Ok(Presenter::Undecided);
        };
        let user_id: String = row.try_get(0)?;
        let expires: Timestamp = row.try_get(1)?;
        let organization: Option<String> = row.try_get(2)?;
        let email: String = row.try_get(3)?;
        let verified: bool = row.try_get(4)?;
        let deactivated: bool = row.try_get(5)?;
        let refused = trim(&email).to_lowercase().ends_with(MESSAGING_SUFFIX)
            || deactivated
            || (self.verified_only && !verified);
        let now = Timestamp::now().0;
        if refused || expires.0 < now {
            return Ok(Presenter::Undecided);
        }
        Ok(Presenter::Person(Person {
            user_id,
            session_id: row.try_get(7)?,
            organization,
            labs: row.try_get::<_, Option<_>>(6)?.unwrap_or_default(),
            due: expires.0 - LASTS_MS + EXTENDED_AFTER_MS <= now && !presented.brief,
        }))
    }

    /// The person who signed in, as a member of the Space that the request names or the session
    /// opens.
    pub async fn identify(&self, db: &Database, headers: &HeaderMap) -> Result<Identity, Error> {
        let person = match self.person(db, headers).await? {
            Presenter::Person(person) if person.due => return Ok(Identity::Undecided),
            Presenter::Person(person) => person,
            Presenter::Stranger => return Ok(Identity::Stranger),
            Presenter::Undecided => return Ok(Identity::Undecided),
        };
        let Person {
            user_id,
            session_id,
            organization,
            labs,
            ..
        } = person;
        let system = db.system("find the Space a request acts in");
        // A background request may outlive the browser account that started it.
        let expected = joined(headers, "x-rakazo-expected-user-id");
        if expected.is_some_and(|expected| expected != user_id) {
            return Ok(Identity::Stranger);
        }
        let requested = joined(headers, "x-rakazo-space-id").filter(|space| !space.is_empty());
        let (row, missing) = match (requested, organization) {
            (Some(space), _) => {
                let sql = r#"SELECT member."spaceId", space."pausedAt" IS NOT NULL
                    FROM "space_members" AS member JOIN "spaces" AS space ON space."id" = member."spaceId"
                    WHERE member."userId" = $1 AND member."spaceId" = $2"#;
                (
                    system.first(sql, &[&user_id, &space]).await?,
                    Identity::Stranger,
                )
            }
            // A paused Space is opened only when it is the member's last.
            (None, Some(organization)) if !organization.is_empty() => {
                let sql = r#"SELECT member."spaceId", space."pausedAt" IS NOT NULL
                    FROM "space_members" AS member JOIN "spaces" AS space ON space."id" = member."spaceId"
                    WHERE member."userId" = $1 AND member."organizationId" = $2 AND space."deletingAt" IS NULL
                    ORDER BY space."pausedAt" ASC NULLS FIRST, space."isDefault" DESC, member."createdAt", member."id"
                    LIMIT 1"#;
                (
                    system.first(sql, &[&user_id, &organization]).await?,
                    Identity::Undecided,
                )
            }
            (None, _) => return Ok(Identity::Undecided),
        };
        let Some(row) = row else {
            return Ok(missing);
        };
        Ok(Identity::Member(Member {
            actor: Actor {
                user_id,
                space_id: row.try_get(0)?,
            },
            session_id,
            space_paused: row.try_get(1)?,
            labs,
        }))
    }
}
