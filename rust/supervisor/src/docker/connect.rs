//! Where Docker answers and how a connection to it is opened, from the variables docker-modem and
//! the Docker CLI read.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_core::logging::error_code;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};
use tokio::process::Command;
use tokio_rustls::TlsConnector;
use url::Url;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

#[derive(Clone)]
pub enum Target {
    Unix(String),
    Tcp {
        host: String,
        port: u16,
        tls: Option<TlsConnector>,
    },
    /// `docker system dial-stdio` on the other machine, reached with the `ssh` command.
    Ssh {
        destination: String,
        port: Option<u16>,
    },
}

fn default_socket(env: Env) -> String {
    let own = env("HOME").map(|home| format!("{home}/.docker/run/docker.sock"));
    own.filter(|socket| Path::new(socket).exists())
        .unwrap_or_else(|| "/var/run/docker.sock".into())
}

/// The Docker socket on this host, or nothing when `DOCKER_HOST` says where Docker is.
pub fn socket_path(env: Env) -> Option<String> {
    if env("DOCKER_HOST").is_some_and(|host| !host.is_empty()) {
        return None;
    }
    if let Some(socket) = env("DOCKER_SOCKET").filter(|socket| !socket.is_empty()) {
        return Some(socket);
    }
    Some(if cfg!(target_os = "macos") {
        default_socket(env)
    } else {
        "/var/run/docker.sock".into()
    })
}

fn tls(env: Env) -> Result<TlsConnector, String> {
    let mut roots = rustls::RootCertStore::empty();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?;
    let Some(folder) = env("DOCKER_CERT_PATH").filter(|folder| !folder.is_empty()) else {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = builder.with_root_certificates(roots).with_no_client_auth();
        return Ok(TlsConnector::from(Arc::new(config)));
    };
    let file = |name: &str| Path::new(&folder).join(name);
    let unusable =
        |name: &str, why: String| format!("DOCKER_CERT_PATH: could not use {name}: {why}");
    let certificates = |name: &str| {
        CertificateDer::pem_file_iter(file(name))
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|error| unusable(name, error.to_string()))
    };
    roots.add_parsable_certificates(certificates("ca.pem")?);
    let key = PrivateKeyDer::from_pem_file(file("key.pem"))
        .map_err(|error| unusable("key.pem", error.to_string()))?;
    let config = builder
        .with_root_certificates(roots)
        .with_client_auth_cert(certificates("cert.pem")?, key)
        .map_err(|error| unusable("cert.pem", error.to_string()))?;
    Ok(TlsConnector::from(Arc::new(config)))
}

impl Target {
    pub fn from_env(env: Env) -> Result<Self, String> {
        if let Some(socket) = socket_path(env) {
            return Ok(Self::Unix(socket));
        }
        let host = env("DOCKER_HOST").unwrap_or_default();
        if let Some(socket) = host.strip_prefix("unix://") {
            return Ok(Self::Unix(if socket.is_empty() {
                default_socket(env)
            } else {
                socket.to_owned()
            }));
        }
        let host = if host.contains("//") {
            host
        } else {
            format!("tcp://{host}")
        };
        let invalid = "DOCKER_HOST env variable should be something like tcp://localhost:1234";
        let url = Url::parse(&host).map_err(|_| invalid)?;
        let name = url
            .host_str()
            .filter(|name| !name.is_empty())
            .ok_or(invalid)?;
        let secure = env("DOCKER_TLS_VERIFY").as_deref() == Some("1") || url.port() == Some(2376);
        if url.scheme() == "ssh" && !secure {
            return Ok(Self::Ssh {
                destination: match url.username() {
                    "" => name.to_owned(),
                    user => format!("{user}@{name}"),
                },
                port: url.port(),
            });
        }
        Ok(Self::Tcp {
            host: name.trim_matches(['[', ']']).to_owned(),
            port: url.port().unwrap_or(if secure { 443 } else { 80 }),
            tls: if secure { Some(tls(env)?) } else { None },
        })
    }

    /// The `Host` header a request to this Docker carries.
    pub fn authority(&self) -> String {
        match self {
            Self::Tcp { host, port, .. } if host.contains(':') => format!("[{host}]:{port}"),
            Self::Tcp { host, port, .. } => format!("{host}:{port}"),
            Self::Unix(_) | Self::Ssh { .. } => "localhost".into(),
        }
    }

    pub async fn connect(&self) -> Result<Box<dyn Stream>, Failure> {
        match self {
            Self::Unix(path) => match UnixStream::connect(path).await {
                Ok(stream) => Ok(Box::new(stream)),
                Err(error) => Err(refused(&error, path)),
            },
            Self::Tcp { host, port, tls } => {
                let stream = connect_tcp(host, *port).await?;
                let Some(tls) = tls else {
                    return Ok(Box::new(stream));
                };
                let name = ServerName::try_from(host.clone())
                    .map_err(|_| Failure::new(format!("Invalid Docker host name: {host}")))?;
                Ok(Box::new(tls.connect(name, stream).await?))
            }
            Self::Ssh { destination, port } => {
                let mut ssh = Command::new("ssh");
                if let Some(port) = port {
                    ssh.args(["-p", &port.to_string()]);
                }
                let mut child = ssh
                    .args(["-T", "-o", "BatchMode=yes", "--", destination])
                    .args(["docker", "system", "dial-stdio"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|error| Failure::new(format!("could not start ssh: {error}")))?;
                let (Some(stdout), Some(stdin)) = (child.stdout.take(), child.stdin.take()) else {
                    return Err(Failure::new("ssh has no pipes"));
                };
                Ok(Box::new(Piped {
                    io: tokio::io::join(stdout, stdin),
                    _child: child,
                }))
            }
        }
    }
}

/// `connect ECONNREFUSED 127.0.0.1:2375`, as Node words it.
pub fn refused(error: &std::io::Error, address: &str) -> Failure {
    match error_code(error) {
        "UNKNOWN" => Failure::new(format!("connect {address}: {error}")),
        code => Failure::new(format!("connect {code} {address}")).with_code(code),
    }
}

pub async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, Failure> {
    let addresses = match tokio::net::lookup_host((host, port)).await {
        Ok(addresses) => addresses.collect::<Vec<_>>(),
        Err(_) => Vec::new(),
    };
    let mut failure = Failure::new(format!("getaddrinfo ENOTFOUND {host}")).with_code("ENOTFOUND");
    for address in addresses {
        match TcpStream::connect(address).await {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => failure = refused(&error, &address.to_string()),
        }
    }
    Err(failure)
}

/// The pipes of a child process, which ends with them.
struct Piped {
    io: tokio::io::Join<tokio::process::ChildStdout, tokio::process::ChildStdin>,
    _child: tokio::process::Child,
}

impl AsyncRead for Piped {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.io).poll_read(context, buffer)
    }
}

impl AsyncWrite for Piped {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.io).poll_write(context, bytes)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.io).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.io).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(pairs: &[(&str, &str)]) -> Result<Target, String> {
        Target::from_env(&|name| {
            let found = pairs.iter().find(|(key, _)| *key == name)?;
            Some(found.1.to_owned())
        })
    }

    #[test]
    fn finds_docker_as_docker_modem_does() {
        let authority = |pairs| target(pairs).unwrap().authority();
        assert!(matches!(target(&[]), Ok(Target::Unix(path)) if path == "/var/run/docker.sock"));
        assert!(
            matches!(target(&[("DOCKER_SOCKET", "/x.sock")]), Ok(Target::Unix(path)) if path == "/x.sock")
        );
        assert!(
            matches!(target(&[("DOCKER_HOST", "unix:///y.sock")]), Ok(Target::Unix(path)) if path == "/y.sock")
        );
        assert_eq!(
            authority(&[("DOCKER_HOST", "10.0.0.2:2375")]),
            "10.0.0.2:2375"
        );
        assert_eq!(authority(&[("DOCKER_HOST", "tcp://[::1]:99")]), "[::1]:99");
        assert!(matches!(
            target(&[("DOCKER_HOST", "tcp://docker:2376")]),
            Ok(Target::Tcp { tls: Some(_), .. })
        ));
        assert!(
            matches!(target(&[("DOCKER_HOST", "ssh://me@box:22")]), Ok(Target::Ssh { destination, port: Some(22) }) if destination == "me@box")
        );
        assert!(target(&[("DOCKER_HOST", "tcp://")]).is_err());
    }
}
