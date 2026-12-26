//! The sealed credentials of tool servers: reads them, and puts others in their place without
//! undoing what another process wrote meanwhile. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-storage.ts`, and `replaceMaterial` in `mcp-oauth.ts`
//! beside it.

use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::oauth::material::{Grant, Material, Merge};
use rakazo_mcp::oauth::refused_credential;

use super::sign_in::secret_in;
use super::{Server, server_in};
use crate::auth::session::Actor;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How often others may be first before a change is given up.
const ATTEMPTS: usize = 5;

/// Keeps others from changing a server's credentials until the transaction ends. Several are held
/// in the order of their ids, so that two holders never wait for each other.
pub async fn hold_credentials(tx: &Transaction, server: &str) -> Result<(), Error> {
    let sql = "SELECT pg_advisory_xact_lock(hashtext('mcp-oauth-material'), hashtext($1))::text";
    tx.rows(sql, &[&server]).await?;
    Ok(())
}

/// Whose a server's credentials are: its organization's, or the member's, in one Space or in all.
#[derive(Default)]
pub struct Owner {
    organization: Option<String>,
    user: Option<String>,
    space: Option<String>,
}

impl Owner {
    pub fn organization(id: &str) -> Self {
        Self {
            organization: Some(id.to_owned()),
            ..Self::default()
        }
    }

    /// Whose those of this server are.
    pub fn of(server: &Server, actor: &Actor) -> Self {
        match &server.organization {
            Some(organization) => Self::organization(organization),
            None => {
                let is_here = server.space.as_ref() == Some(&actor.space_id);
                let is_shared = server.all_spaces || !server.further.is_empty();
                Self::member(actor, is_shared || !is_here)
            }
        }
    }

    /// Those of a server that is in more than one Space are read from each.
    pub fn member(actor: &Actor, is_everywhere: bool) -> Self {
        Self {
            organization: None,
            user: Some(actor.user_id.clone()),
            space: (!is_everywhere).then(|| actor.space_id.clone()),
        }
    }
}

/// Credentials, sealed for the row they are in.
pub struct Sealed {
    pub id: String,
    pub text: String,
}

impl Sealed {
    pub async fn new(call: &Call, material: &Material) -> Result<Self, Error> {
        let id = row_id::create()?;
        let sealer = &call.services.sealer;
        let text = sealer.seal(&material.written(), &id).await?;
        Ok(Self { id, text })
    }

    /// What they are. Those that cannot be read are none.
    pub async fn material(&self, call: &Call) -> Material {
        self.opened(call).await.unwrap_or_default()
    }

    /// The same where one that cannot be opened is not the same as one that holds nothing that can
    /// be read.
    pub async fn read(&self, call: &Call) -> Result<Option<Material>, Failure> {
        let text = call.services.sealer.open(&self.text, &self.id).await?;
        let is_material = parse_json::<serde_json::Value>(&text).is_ok_and(|it| it.is_object());
        Ok(is_material.then(|| Material::read(&text)))
    }

    /// The same for who has to know that they cannot be read.
    pub async fn opened(&self, call: &Call) -> Result<Material, Failure> {
        let text = call.services.sealer.open(&self.text, &self.id).await?;
        parse_json::<serde_json::Value>(&text)?;
        Ok(Material::read(&text))
    }

    pub async fn insert(&self, tx: &Transaction, owner: &Owner) -> Result<(), Error> {
        let sql = r#"INSERT INTO "secrets" ("id", "organizationId", "userId", "spaceId", "kind", "ciphertext", "createdAt")
            VALUES ($1, $2, $3, $4, 'mcp', $5, $6)"#;
        let params: [&dyn Param; 6] = [
            &self.id,
            &owner.organization,
            &owner.user,
            &owner.space,
            &self.text,
            &Timestamp::now(),
        ];
        tx.execute(sql, &params).await?;
        Ok(())
    }
}

/// What was kept for a server at one moment.
pub struct Snapshot {
    pub endpoint: Option<String>,
    /// The row its credentials are in, also where the member cannot read that.
    pub secret: Option<String>,
    pub stored: Option<Sealed>,
    owner: Owner,
}

impl Snapshot {
    /// Reads what is kept for a server that the member uses here. One that has moved from the
    /// address `at` is refused; nothing takes any address.
    pub async fn read(
        db: &impl Queries,
        actor: &Actor,
        server: &str,
        at: Option<Option<&str>>,
    ) -> Result<Self, Error> {
        let sql = format!(
            r#"SELECT item."endpoint", item."secretId", secret."id", secret."ciphertext", item."organizationId",
                    item."allSpaces" OR item."spaceId" IS DISTINCT FROM $1
                        OR EXISTS (SELECT 1 FROM "mcp_server_spaces" WHERE "serverId" = item."id")
                FROM "mcp_servers" AS item
                LEFT JOIN "secrets" AS secret ON secret."id" = item."secretId" AND {}
                WHERE item."id" = $3 AND {}"#,
            secret_in("secret"),
            server_in("item")
        );
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &server];
        let Some(row) = db.first(&sql, &params).await? else {
            return Err(refused_credential("MCP server is unavailable").into());
        };
        let endpoint: Option<String> = row.try_get(0)?;
        if at.is_some_and(|at| at != endpoint.as_deref()) {
            let message = "MCP server endpoint changed during authorization; reconnect this server";
            return Err(refused_credential(message).into());
        }
        let stored: (Option<String>, Option<String>) = (row.try_get(2)?, row.try_get(3)?);
        let organization: Option<String> = row.try_get(4)?;
        Ok(Self {
            endpoint,
            secret: row.try_get(1)?,
            stored: stored.0.zip(stored.1).map(|(id, text)| Sealed { id, text }),
            owner: match organization {
                Some(organization) => Owner::organization(&organization),
                None => Owner::member(actor, row.try_get(5)?),
            },
        })
    }

    pub async fn material(&self, call: &Call) -> Material {
        self.opened(call).await.unwrap_or_default()
    }

    pub async fn opened(&self, call: &Call) -> Result<Material, Failure> {
        match &self.stored {
            Some(stored) => stored.opened(call).await,
            None => Ok(Material::default()),
        }
    }

    /// Puts credentials in place of these, and answers the server's revision, or nothing where
    /// others were first. The caller holds the server's credentials.
    pub async fn replace(
        &self,
        tx: &Transaction,
        actor: &Actor,
        server: &str,
        next: Option<&Sealed>,
        raises_revision: bool,
    ) -> Result<Option<i32>, Error> {
        let now = Self::read(tx, actor, server, None).await?;
        if now.endpoint != self.endpoint || now.secret != self.secret {
            return Ok(None);
        }
        if let Some(secret) = &now.secret {
            let text = locked(tx, actor, secret).await?;
            if text.as_ref() != self.stored.as_ref().map(|stored| &stored.text) {
                return Ok(None);
            }
        }
        if let Some(next) = next {
            next.insert(tx, &now.owner).await?;
        }
        let id = next.map(|next| &next.id);
        let sql = r#"UPDATE "mcp_servers" SET "secretId" = $2, "revision" = "revision" + $3, "updatedAt" = $4
            WHERE "id" = $1 RETURNING "revision""#;
        let params: [&dyn Param; 4] =
            [&server, &id, &i32::from(raises_revision), &Timestamp::now()];
        let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
        if let Some(secret) = &now.secret {
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1"#;
            tx.execute(sql, &[secret]).await?;
        }
        Ok(Some(row.try_get(0)?))
    }
}

/// What is in this row, where the member reads it here.
pub async fn sealed(db: &impl Queries, actor: &Actor, id: &str) -> Result<Option<Sealed>, Error> {
    let sql = format!(
        r#"SELECT item."ciphertext" FROM "secrets" AS item WHERE item."id" = $3 AND {}"#,
        secret_in("item")
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &id];
    let row = db.first(&sql, &params).await?;
    let text = row.map(|row| row.try_get(0)).transpose()?;
    Ok(text.map(|text| Sealed {
        id: id.to_owned(),
        text,
    }))
}

/// The credentials in a row, which nobody changes before the transaction ends.
pub async fn locked(
    tx: &Transaction,
    actor: &Actor,
    secret: &str,
) -> Result<Option<String>, Error> {
    let sql = format!(
        r#"SELECT item."ciphertext" FROM "secrets" AS item WHERE item."id" = $3 AND {} FOR UPDATE"#,
        secret_in("item")
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &secret];
    let row = tx.first(&sql, &params).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// How a sign-in's credentials replace what is kept.
pub struct Replacing<'a> {
    pub merge: Merge<'a>,
    /// The address that the server still has to have; nothing takes any.
    pub at: Option<Option<&'a str>>,
    pub raises_revision: bool,
}

/// Keeps what a sign-in holds, and answers the server's revision. `kept` is the grant that stayed
/// in place of the sign-in's, also where nothing could be saved.
pub async fn replace(
    call: &Call,
    server: &str,
    material: &Material,
    how: &Replacing<'_>,
    kept: &mut Option<Grant>,
) -> Result<i32, Error> {
    for _ in 0..ATTEMPTS {
        // Sealing takes a while, so that no transaction is open meanwhile.
        let before = Snapshot::read(&call.db, &call.actor, server, how.at).await?;
        let merged = before.material(call).await.merged(material, how.merge)?;
        *kept = merged.kept;
        let next = merged.material;
        let next = if next.holds_credential() || next.generation() > 0 {
            Some(Sealed::new(call, &next).await?)
        } else {
            None
        };
        let tx = call.db.begin(Options::default()).await?;
        hold_credentials(&tx, server).await?;
        let revision = before
            .replace(&tx, &call.actor, server, next.as_ref(), how.raises_revision)
            .await?;
        if let Some(revision) = revision {
            tx.commit().await?;
            return Ok(revision);
        }
    }
    let message = "MCP credentials changed during authorization; retry";
    Err(refused_credential(message).into())
}
