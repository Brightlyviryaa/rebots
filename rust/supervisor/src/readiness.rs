//! Where a browser finds a computer's screen, once it answers.

use std::sync::Arc;
use std::time::Duration;

use http::Request;
use http::header::HOST;
use hyper_util::rt::TokioIo;
use rakazo_core::body::{OwnedTask, empty};
use rakazo_core::failure::Failure;
use serde_json::Value;
use tokio::time::Instant;
use url::Url;

use crate::app::App;
use crate::computer::{VIEW_PORT, endpoint, network_of, text};
use crate::docker::connect_tcp;
use crate::settings::ScreenNetwork;

const READY_LIMIT: Duration = Duration::from_secs(45);
const TRY_LIMIT: Duration = Duration::from_millis(1_500);
const TRY_AGAIN: Duration = Duration::from_millis(300);
const LOOKS: u32 = 30;

/// Asks for the page the viewer loads: Docker publishes the port, and accepts connections on it,
/// before the screen serves anything.
async fn answers(host: &str, port: u16) -> bool {
    let ask = async {
        let stream = connect_tcp(host, port).await.ok()?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .ok()?;
        let _connection = OwnedTask::spawn(async move {
            let _ = connection.await;
        });
        let request = Request::get("/embed.html")
            .header(HOST, format!("{host}:{port}"))
            .body(empty())
            .ok()?;
        let response = sender.send_request(request).await.ok()?;
        Some(response.status().is_success())
    };
    let answered = tokio::time::timeout(TRY_LIMIT, ask).await;
    answered.ok().flatten().unwrap_or(false)
}

async fn becomes_ready(host: &str, port: u16) -> bool {
    let started = Instant::now();
    loop {
        if answers(host, port).await {
            return true;
        }
        tokio::time::sleep(TRY_AGAIN).await;
        if started.elapsed() >= READY_LIMIT {
            return false;
        }
    }
}

impl App {
    /// A browser cannot load a computer's own address, so only the Compose modes, whose proxy is on
    /// the computer's network, use it.
    fn screen_target(&self, info: &Value) -> Option<(String, String)> {
        let filled = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        if self.screen_network() == ScreenNetwork::Published {
            let ports = info.pointer("/NetworkSettings/Ports")?;
            let published = ports.get(format!("{VIEW_PORT}/tcp"))?.get(0)?;
            let published = filled(text(published, "/HostPort")?)?;
            return Some((self.settings.screen_host.clone(), published));
        }
        let address = text(endpoint(info, network_of(info)?)?, "/IPAddress")?;
        Some((filled(address)?, VIEW_PORT.to_owned()))
    }

    /// The address of a screen that is ready, with the token that opens it.
    pub async fn screen_url(
        self: &Arc<Self>,
        id: &str,
        info: &Arc<Value>,
        token: &str,
    ) -> Result<String, Failure> {
        let mut info = info.clone();
        for _ in 0..LOOKS {
            self.rejoin_network(&info).await?;
            let Some((host, port)) = self.screen_target(&info) else {
                tokio::time::sleep(Duration::from_millis(100)).await;
                info = Arc::new(self.docker.container(id).await?);
                continue;
            };
            let invalid = || Failure::new("computer screen has no valid address");
            let number = port.parse().map_err(|_| invalid())?;
            if !becomes_ready(&host, number).await {
                return Err(Failure::new("computer screen did not become ready in time"));
            }
            let url = format!("http://{host}:{port}/embed.html");
            let mut url = Url::parse(&url).map_err(|_| invalid())?;
            url.query_pairs_mut()
                .append_pair("path", &format!("websockify?token={token}"));
            return Ok(url.into());
        }
        Err(Failure::new("computer screen port was not published"))
    }
}
