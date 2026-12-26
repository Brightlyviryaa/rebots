//! Outbound connections: one pooled client per kind of upstream, and TLS trust.

use std::sync::Arc;
use std::time::Duration;

use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;

use crate::body::Body;
use crate::egress::{CONNECT, Check, Egress, Proxies};

pub type Connector = HttpsConnector<Egress>;
pub type HttpClient = Client<Connector, Body>;

/// Finds a peer that vanished without closing, so its sockets and buffers are released.
pub const KEEPALIVE: Duration = Duration::from_secs(60);
/// Idle connections are dropped before the API's own 125-second limit, so none is reused late.
const POOL_IDLE: Duration = Duration::from_secs(90);
const POOL_IDLE_PER_HOST: usize = 32;
/// The largest response head an upstream may send.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// Mozilla's roots, plus the operator's own file when `NODE_EXTRA_CA_CERTS` names one. Also
/// returns why that file could not be read, for the caller to log.
pub fn trusted_roots(
    env: &dyn Fn(&str) -> Option<String>,
) -> (rustls::RootCertStore, Option<String>) {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut ignored = None;
    if let Some(file) = env("NODE_EXTRA_CA_CERTS").filter(|file| !file.is_empty()) {
        match CertificateDer::pem_file_iter(&file) {
            Ok(certificates) => {
                roots.add_parsable_certificates(certificates.filter_map(Result::ok));
            }
            Err(error) => ignored = Some(error.to_string()),
        }
    }
    (roots, ignored)
}

/// Whose certificates this process believes.
#[derive(Clone)]
pub struct Trust(Arc<rustls::ClientConfig>);

impl Trust {
    /// Also returns why the operator's certificates were ignored.
    pub fn from_env(
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<(Self, Option<String>), rustls::Error> {
        let (roots, ignored) = trusted_roots(env);
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok((Self(Arc::new(tls)), ignored))
    }

    /// Connects through `proxies`, and only to addresses that `check` lets through.
    pub fn connector(&self, proxies: Proxies, check: Option<Check>) -> Connector {
        self.connector_within(Arc::new(proxies), check, CONNECT)
    }

    /// As [`Self::connector`], for ways that must be open within `limit`.
    pub fn connector_within(
        &self,
        proxies: Arc<Proxies>,
        check: Option<Check>,
        limit: Duration,
    ) -> Connector {
        let egress = Egress {
            proxies,
            check,
            limit,
            tls: self.0.clone(),
        };
        HttpsConnectorBuilder::new()
            .with_tls_config((*self.0).clone())
            .https_or_http()
            .enable_http1()
            .wrap_connector(egress)
    }
}

/// How connections to this server's own services are made, and why the operator's certificates
/// were ignored.
pub fn connector(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<(Connector, Option<String>), rustls::Error> {
    let (trust, ignored) = Trust::from_env(env)?;
    Ok((trust.connector(Proxies::default(), None), ignored))
}

pub fn client(connector: Connector) -> HttpClient {
    Client::builder(TokioExecutor::new())
        .pool_timer(TokioTimer::new())
        .pool_idle_timeout(POOL_IDLE)
        .pool_max_idle_per_host(POOL_IDLE_PER_HOST)
        .http1_max_buf_size(MAX_HEAD_BYTES)
        .build(connector)
}
