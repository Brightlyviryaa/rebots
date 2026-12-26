//! Takes a person out of a Space. What they made there for everyone goes to the Space's owner, so
//! that nothing goes on with the accounts of someone who left, and what was theirs alone is
//! deleted. Mirrors `departSpace` in `packages/db/src/spaces/space-members.ts` and
//! `apps/api/src/spaces/space-departure.ts`.

mod handover;
mod rehome;

use indexmap::IndexMap;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Isolation, Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::{not_found, owner_required, require_owner};
use crate::auth::session::Actor;
use crate::organizations::{GUEST, Role, lock, role};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::stop::{Which, assert_off_computers, cancelled, end, ids, release_computers};
use crate::runs::{continuation, wake};

fn no_member() -> Error {
    ClientError::new(Kind::NotFound, "Member not found").into()
}

fn owner_stays() -> Error {
    ClientError::new(Kind::BadRequest, "The space owner cannot be removed").into()
}

fn owner_deletes() -> Error {
    let message = "The space owner cannot leave; delete the space instead";
    ClientError::new(Kind::BadRequest, message).into()
}

/// Why a person goes.
#[derive(Clone, Copy)]
pub enum Way<'a> {
    /// This owner of the Space takes them out.
    Removed(&'a str),
    Leaves,
    /// This manager took them out of the organization. A Space of theirs goes to someone who
    /// stays, or else to the manager.
    Organization(&'a str),
}

/// Someone else in the Space.
struct Peer {
    /// Their place in it.
    id: String,
    user: String,
    owns: bool,
    /// Whether this Space is all they have in its organization.
    guest: bool,
}

/// A person who is leaving, in the transaction that moves what was theirs.
struct Leaving<'a> {
    tx: &'a Transaction,
    space: &'a str,
    user: &'a str,
    organization: &'a str,
    owned: bool,
    now: Timestamp,
}

/// A departure that is committed, with what is left to be told and started.
pub struct Departure {
    /// In the Space they left, for whom everything there is within reach.
    call: Call,
    runs: Vec<String>,
    /// The newest event of each chat where work ended.
    events: IndexMap<String, i32>,
    /// Runs for those who waited behind that work.
    next: Vec<String>,
    unpaired: bool,
}

/// Takes someone else out of the Space, for its owner.
pub async fn remove(call: &Call, space: &str, user: &str) -> Result<Departure, Error> {
    let own = &call.actor.user_id;
    require_owner(&call.db, space, own).await?;
    let stored = place(&call.db, space, user).await?.ok_or_else(no_member)?;
    if user == own || role(&stored) == Role::Owner {
        return Err(owner_stays());
    }
    let departure = depart(call, space, user, Way::Removed(own)).await?;
    departure.ok_or_else(no_member)
}

pub async fn leave(call: &Call, space: &str) -> Result<Departure, Error> {
    let own = &call.actor.user_id;
    let stored = place(&call.db, space, own).await?.ok_or_else(not_found)?;
    if role(&stored) == Role::Owner {
        return Err(owner_deletes());
    }
    let departure = depart(call, space, own, Way::Leaves).await?;
    departure.ok_or_else(no_member)
}

/// The role of a person in the Space.
async fn place(db: &impl Queries, space: &str, user: &str) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "role" FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let row = db.first(sql, &[&space, &user]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// The Space someone sees after losing one: their own default Space, or else the oldest they own,
/// or else the oldest they belong to.
pub async fn fallback(
    db: &impl Queries,
    user: &str,
    except: Option<&str>,
) -> Result<Option<String>, Error> {
    let sql = r#"SELECT placed."spaceId", placed."role", space."isDefault" FROM "space_members" AS placed
        JOIN "spaces" AS space ON space."id" = placed."spaceId"
        WHERE placed."userId" = $1 AND space."deletingAt" IS NULL AND ($2::text IS NULL OR placed."spaceId" <> $2)
        ORDER BY placed."createdAt", placed."id""#;
    let mut best: Option<(u8, String)> = None;
    for row in db.rows(sql, &[&user, &except]).await? {
        let owns = role(row.try_get(1)?) == Role::Owner;
        let rank = match (owns, row.try_get(2)?) {
            (true, true) => 0,
            (true, false) => 1,
            _ => 2,
        };
        if best.as_ref().is_none_or(|(known, _)| rank < *known) {
            best = Some((rank, row.try_get(0)?));
        }
    }
    Ok(best.map(|(_, space)| space))
}

/// Takes the person out, if they are there. Where that takes a computer that is on, which only the
/// TypeScript API can reach, nothing has changed and the request is passed on.
pub async fn depart(
    call: &Call,
    space: &str,
    user: &str,
    way: Way<'_>,
) -> Result<Option<Departure>, Error> {
    let db = &call.services.db;
    let call = Call {
        actor: Actor {
            space_id: space.to_owned(),
            user_id: call.actor.user_id.clone(),
        },
        // What is theirs in the Space is out of the owner's reach.
        db: db.system("move a departing member's Space content to its owner"),
        ..call.clone()
    };
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    let work = async || {
        let tx = call.db.begin(options).await?;
        let departure = depart_in(&call, &tx, user, way).await?;
        tx.commit().await?;
        Ok::<_, Error>(departure)
    };
    retry_conflicts(work).await
}

async fn depart_in(
    call: &Call,
    tx: &Transaction,
    user: &str,
    way: Way<'_>,
) -> Result<Option<Departure>, Error> {
    let space = call.actor.space_id.as_str();
    lock(tx, space).await?;
    let sql = r#"SELECT "id", "organizationId", "role" FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let Some(own) = tx.first(sql, &[&space, &user]).await? else {
        return Ok(None);
    };
    let (own_place, organization): (String, String) = (own.try_get(0)?, own.try_get(1)?);
    let leaving = Leaving {
        tx,
        space,
        user,
        organization: &organization,
        owned: role(own.try_get(2)?) == Role::Owner,
        now: Timestamp::now(),
    };
    if let Way::Organization(_) = way {
        // Someone who was invited back meanwhile stays.
        let sql = r#"SELECT "id" FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" = $3 FOR UPDATE"#;
        let guest = tx.first(sql, &[&organization, &user, &GUEST]).await?;
        if guest.is_none() {
            return Ok(None);
        }
    }
    let peers = leaving.peers().await?;
    let owner = leaving.owner(&peers, way).await?;

    let runs = end_work(call, &leaving).await?;
    let sql = r#"DELETE FROM "steering_messages" AS told USING "bots" AS bot
        WHERE told."userId" = $1 AND bot."id" = told."botId" AND bot."spaceId" = $2"#;
    // What they said and nobody read yet would start work as them.
    tx.execute(sql, &[&user, &space]).await?;
    let mut next = Vec::new();
    for (thread, bot) in runs.places {
        next.extend(continuation::queue(call, tx, &thread, &bot).await?);
    }
    leaving.hand_on(&owner).await?;
    let unpaired = leaving.unpair_browsers().await?;
    leaving.forget(&own_place).await?;
    Ok(Some(Departure {
        call: call.clone(),
        runs: runs.ids,
        events: runs.events,
        next,
        unpaired,
    }))
}

/// What someone's work in a Space came to.
struct Ended {
    ids: Vec<String>,
    events: IndexMap<String, i32>,
    /// The chats it was in, each with its bot.
    places: Vec<(String, String)>,
}

/// Ends what goes on as them there: it uses their accounts.
async fn end_work(call: &Call, leaving: &Leaving<'_>) -> Result<Ended, Error> {
    let Leaving {
        tx, space, user, ..
    } = *leaving;
    let which = Which {
        person: Some((space, user)),
        ..Which::default()
    };
    let runs = end(call, tx, which, leaving.now).await?;
    let ids = ids(&runs);
    assert_off_computers(tx, &ids).await?;
    let sql = r#"DELETE FROM "events" WHERE "type" = 'thread.progress' AND "runId" = ANY($1)"#;
    tx.execute(sql, &[&ids]).await?;
    let mut events = IndexMap::new();
    let mut places = Vec::new();
    for run in &runs {
        let seq = cancelled(call, tx, run, leaving.now).await?;
        events.insert(run.thread.clone(), seq);
        let place = (run.thread.clone(), run.bot.clone());
        if !places.contains(&place) {
            places.push(place);
        }
    }
    Ok(Ended {
        ids,
        events,
        places,
    })
}

impl Leaving<'_> {
    /// Everyone else, those who came first before others.
    async fn peers(&self) -> Result<Vec<Peer>, Error> {
        let sql = r#"SELECT placed."id", placed."userId", placed."role", member."role" FROM "space_members" AS placed
            JOIN "member" ON member."organizationId" = placed."organizationId" AND member."userId" = placed."userId"
            WHERE placed."spaceId" = $1 AND placed."userId" <> $2 ORDER BY placed."createdAt", placed."id""#;
        let rows = self.tx.rows(sql, &[&self.space, &self.user]).await?;
        let peers = rows.iter().map(|row| {
            Ok(Peer {
                id: row.try_get(0)?,
                user: row.try_get(1)?,
                owns: role(row.try_get(2)?) == Role::Owner,
                guest: row.try_get::<_, &str>(3)? == GUEST,
            })
        });
        peers.collect()
    }

    /// Whose everything becomes, if the person may go this way. Checked under the Space's lock,
    /// because it may have changed hands since it was asked for.
    async fn owner(&self, peers: &[Peer], way: Way<'_>) -> Result<String, Error> {
        let mut owner = peers.iter().find(|peer| peer.owns);
        match way {
            Way::Removed(by) => {
                if !peers.iter().any(|peer| peer.owns && peer.user == by) {
                    return Err(owner_required());
                }
                if self.owned {
                    return Err(owner_stays());
                }
            }
            Way::Leaves if self.owned => return Err(owner_deletes()),
            Way::Leaves => {}
            Way::Organization(by) => {
                // An owner who is a guest is on their way out themselves.
                let stays = peers.iter().find(|peer| peer.owns && !peer.guest);
                if stays.is_none() && self.owned {
                    return self.hand_over(peers, by).await;
                }
                owner = stays.or(owner);
            }
        }
        owner
            .map(|owner| owner.user.clone())
            .ok_or_else(owner_stays)
    }

    /// Ends the pairing of their browsers, whose sign-ins the bots of the Space use.
    async fn unpair_browsers(&self) -> Result<bool, Error> {
        let sql = r#"UPDATE "browser_sync_connections" SET "revokedAt" = $3, "revision" = "revision" + 1, "updatedAt" = $3
            WHERE "spaceId" = $1 AND "userId" = $2 AND "revokedAt" IS NULL RETURNING "id""#;
        let params: [&dyn Param; 3] = [&self.space, &self.user, &self.now];
        let rows = self.tx.rows(sql, &params).await?;
        if rows.is_empty() {
            return Ok(false);
        }
        let ids = rows.iter().map(|row| row.try_get(0));
        let ids: Vec<String> = ids.collect::<Result<_, _>>()?;
        let sql = r#"DELETE FROM "browser_sync_sites" WHERE "connectionId" = ANY($1)"#;
        self.tx.execute(sql, &[&ids]).await?;
        // Browsers that are open have to forget them too.
        let sql = r#"SELECT 1 FROM "computers"
            WHERE "spaceId" = $1 AND "state" = 'running' AND "providerRef" <> '' LIMIT 1"#;
        match self.tx.first(sql, &[&self.space]).await? {
            Some(_) => Err(Error::Elsewhere),
            None => Ok(true),
        }
    }

    /// Deletes what was theirs alone, and last of all their place.
    async fn forget(&self, place: &str) -> Result<(), Error> {
        let Self {
            tx, space, user, ..
        } = *self;
        for table in ["bot_secrets", "vault_credentials"] {
            self.clear(table, "userId").await?;
        }
        let sql = r#"DELETE FROM "bot_mcp_servers" AS chosen WHERE chosen."spaceId" = $1 AND (chosen."userId" = $2
            OR EXISTS (SELECT 1 FROM "mcp_servers" AS server WHERE server."id" = chosen."serverId" AND server."userId" = $2))"#;
        tx.execute(sql, &[&space, &user]).await?;
        rehome::shared(tx, space, user).await?;
        for table in [
            "capability_installs",
            "mcp_servers",
            "agent_skills",
            "mcp_server_spaces",
            "capability_install_spaces",
            "agent_skill_spaces",
            // An item of theirs that they limited here stays limited, for when they come back.
            "vault_credential_bots",
            "mcp_oauth_sessions",
            "model_oauth_sessions",
            "connections",
            "messaging_identities",
            "messaging_link_codes",
            "messaging_installations",
            "messaging_install_sessions",
            "action_auto_review_preferences",
            "notification_preferences",
            "secrets",
        ] {
            self.clear(table, "userId").await?;
        }
        self.clear("action_approval_rules", "createdByUserId")
            .await?;
        // Nobody joins on their word any more, themselves included.
        let sql = r#"DELETE FROM "space_invites" WHERE "spaceId" = $1 AND "createdByUserId" = $2 AND "acceptedAt" IS NULL"#;
        tx.execute(sql, &[&space, &user]).await?;
        let sql = r#"DELETE FROM "space_members" WHERE "id" = $1"#;
        tx.execute(sql, &[&place]).await?;
        forget_guest(tx, self.organization, user).await
    }

    async fn clear(&self, table: &str, owner: &str) -> Result<(), Error> {
        let sql = format!(r#"DELETE FROM "{table}" WHERE "spaceId" = $1 AND "{owner}" = $2"#);
        self.tx.execute(&sql, &[&self.space, &self.user]).await?;
        Ok(())
    }
}

/// A guest belongs to an organization only through its Spaces.
pub async fn forget_guest(db: &impl Queries, organization: &str, user: &str) -> Result<(), Error> {
    let sql = r#"DELETE FROM "member" WHERE "organizationId" = $1 AND "userId" = $2 AND "role" = $3
        AND NOT EXISTS (SELECT 1 FROM "space_members" AS placed
            WHERE placed."organizationId" = $1 AND placed."userId" = $2)"#;
    db.execute(sql, &[&organization, &user, &GUEST]).await?;
    Ok(())
}

impl Departure {
    /// Tells everyone there, lets others have the computers, and starts what waited.
    pub async fn finish(self) {
        let Self { call, .. } = &self;
        let (signals, space) = (&call.services.signals, &call.actor.space_id);
        for (thread, seq) in &self.events {
            signals.thread_changed(thread, *seq);
        }
        // Someone may have become an owner, and the routines have another one and are paused.
        signals.space_changed(space, "capabilities");
        signals.space_changed(space, "routines");
        if !self.runs.is_empty() {
            signals.space_changed(space, "runs");
        }
        let release = async {
            release_computers(&call.db, &self.runs)
                .await
                .map_err(Error::into_failure)
        };
        let log = &call.services.log;
        log.best_effort("space departure run teardown", release)
            .await;
        for run in &self.next {
            wake(call, run).await;
        }
        if self.unpaired {
            signals.space_changed(space, "browserSync");
        }
    }
}
