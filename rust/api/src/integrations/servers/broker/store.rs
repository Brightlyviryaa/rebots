//! Keeps what a sign-in to a tool server holds in the database, and renews its tokens so that each
//! refresh token is spent once, whichever process needs it.

use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_core::logging::inherit;
use rakazo_mcp::network::Network;
use rakazo_mcp::oauth::default_clients::Clients;
use rakazo_mcp::oauth::endpoint::INVALID_GRANT;
use rakazo_mcp::oauth::exchange::renewed;
use rakazo_mcp::oauth::material::{Grant, GrantKey, Material, Merge, is_over, now, object, text};
use rakazo_mcp::oauth::refuses_credential;
use rakazo_mcp::oauth::sign_in::{Settings, SignIn, Store, Work};
use tokio::task::JoinHandle;

use crate::integrations::servers::address::network;
use crate::integrations::servers::default_clients;
use crate::integrations::servers::kept::{Replacing, Sealed, Snapshot, hold_credentials, replace};
use crate::models::outside::Asker;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Where one server's sign-in is kept.
struct Place {
    call: Call,
    server: String,
    /// The address it is for, or nothing for a server that runs as a command.
    endpoint: Option<String>,
}

struct Kept {
    place: Arc<Place>,
    renews: bool,
}

/// A sign-in to a server with what is kept for it. What it learns is kept while the server has this
/// address.
pub fn sign_in(call: &Call, server: &str, material: Material, settings: Settings) -> Arc<SignIn> {
    let endpoint = settings.endpoint.clone();
    let bound = material.client();
    let bound = bound.and_then(|client| text(client, "authorization_server"));
    let store = Kept {
        // A command's tokens are renewed at the server its client is for.
        renews: endpoint.is_some() || bound.is_some(),
        place: Arc::new(Place {
            call: call.clone(),
            server: server.to_owned(),
            endpoint,
        }),
    };
    let log = call.services.log.clone();
    Arc::new(SignIn::new(material, Arc::new(store), settings, log))
}

/// A renewed grant that is not kept yet, and the one it replaces.
struct Renewed {
    material: Material,
    grant: Grant,
    spent: GrantKey,
}

/// What came of work that went on by itself.
async fn ended<T>(work: JoinHandle<Result<T, Error>>) -> Result<T, Failure> {
    match work.await {
        Ok(done) => done.map_err(Error::into_failure),
        Err(error) => Err(Failure::of(&error)),
    }
}

impl Store for Kept {
    fn keep(&self, material: Material, seen: Option<GrantKey>) -> Work<Option<Grant>> {
        let place = self.place.clone();
        let tasks = place.call.services.signals.tasks.clone();
        // A connection that is given up on must not lose tokens it was issued.
        let work = tasks.spawn(inherit(async move {
            let mut kept = None;
            let how = Replacing {
                merge: Merge {
                    seen: seen.as_ref(),
                    ..Merge::default()
                },
                at: Some(place.endpoint.as_deref()),
                raises_revision: false,
            };
            replace(&place.call, &place.server, &material, &how, &mut kept).await?;
            Ok(kept)
        }));
        Box::pin(ended(work))
    }

    fn renews(&self) -> bool {
        self.renews
    }

    fn renew(&self, refresh_token: String) -> Work<Grant> {
        let place = self.place.clone();
        let tasks = place.call.services.signals.tasks.clone();
        let work = async move { place.renew(&refresh_token).await };
        Box::pin(ended(tasks.spawn(inherit(work))))
    }
}

impl Place {
    /// Renews the grant that is kept, unless another process already replaced the one that this one
    /// holds. The server's credentials are held meanwhile.
    async fn renew(&self, held: &str) -> Result<Grant, Error> {
        // Both are read before the lock takes a connection.
        let defaults = default_clients::all(&self.call).await?;
        let network = network(&Asker::of(&self.call));
        let mut new = None;
        let failed = match self
            .in_turn(held, (&defaults.0, defaults.1), network, &mut new)
            .await
        {
            Ok(grant) => return Ok(grant),
            Err(error) => error.into_failure(),
        };
        let Some(Renewed {
            material,
            grant,
            spent,
        }) = new
        else {
            return Err(failed.into());
        };
        if refuses_credential(&failed) {
            return Err(failed.into());
        }
        // The kept token is spent, so the new one has to be kept in its place. A sign-in or its end
        // that came in between stays.
        let log = &self.call.services.log;
        let message = "MCP OAuth refresh commit failed; storing the rotated grant again";
        log.warn(message, &[]);
        let mut kept = None;
        let how = Replacing {
            merge: Merge {
                seen: Some(&spent),
                over_none: true,
                ends_others: false,
            },
            at: Some(self.endpoint.as_deref()),
            raises_revision: false,
        };
        let done = replace(&self.call, &self.server, &material, &how, &mut kept).await;
        match done.map_err(Error::into_failure) {
            Err(failure) if refuses_credential(&failure) => Err(failure.into()),
            _ => Ok(kept.unwrap_or(grant)),
        }
    }

    async fn in_turn(
        &self,
        held: &str,
        defaults: (&Clients, bool),
        network: Network,
        new: &mut Option<Renewed>,
    ) -> Result<Grant, Error> {
        let (call, server) = (&self.call, &self.server);
        let endpoint = self.endpoint.as_deref();
        let tx = call.db.begin_renewal().await?;
        hold_credentials(&tx, server).await?;
        let before = Snapshot::read(&tx, &call.actor, server, Some(endpoint)).await?;
        let mut material = before.material(call).await;
        let stored = Grant::of(material.oauth.as_ref());
        let oauth = material.oauth.as_ref();
        let current = oauth.and_then(|oauth| text(object(oauth, "tokens")?, "refresh_token"));
        let Some((oauth, current)) = oauth.zip(current) else {
            return Ok(stored);
        };
        if current != held && !is_over(oauth) {
            return Ok(stored);
        }
        let asked = renewed(&material, current, endpoint, defaults, network).await;
        let grant = match asked {
            Ok(tokens) => Grant {
                tokens: Some(tokens),
                obtained_at: Some(now().into()),
            },
            // Nobody else spends the token meanwhile, so the grant was withdrawn.
            Err(failure) if failure.is(INVALID_GRANT) => Grant::default(),
            Err(failure) => return Err(failure.into()),
        };
        if let Some(oauth) = &mut material.oauth {
            grant.clone().apply(oauth);
        }
        if grant.tokens.is_some() {
            *new = Some(Renewed {
                material: material.clone(),
                grant: grant.clone(),
                spent: stored.key(),
            });
        }
        let next = Sealed::new(call, &material).await?;
        let next = Some(&next);
        let kept = before.replace(&tx, &call.actor, server, next, false);
        if kept.await?.is_none() {
            let message = "MCP credentials changed during refresh; retry";
            return Err(Failure::new(message).into());
        }
        tx.commit().await?;
        Ok(grant)
    }
}
