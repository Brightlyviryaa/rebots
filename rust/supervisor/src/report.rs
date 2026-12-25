//! `rakazo-supervisor egress`: prints what the running supervisor found out about egress.

use std::io::Write;
use std::time::Duration;

use http::header::{AUTHORIZATION, HOST};
use http::{HeaderValue, Request, StatusCode};
use hyper_util::rt::TokioIo;
use rakazo_core::body::{OwnedTask, empty, read_limited};
use rakazo_core::secrets::supervisor_token;

use crate::docker::connect_tcp;

const LIMIT: Duration = Duration::from_secs(5);
const MAX_REPORT_BYTES: usize = 64 * 1024;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

async fn report(port: u16, authorization: HeaderValue) -> Result<String, String> {
    let host = "127.0.0.1";
    let stream = connect_tcp(host, port)
        .await
        .map_err(|error| error.to_string())?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|error| error.to_string())?;
    let _connection = OwnedTask::spawn(async move {
        let _ = connection.await;
    });
    let request = Request::get("/diagnostics/egress")
        .header(HOST, format!("{host}:{port}"))
        .header(AUTHORIZATION, authorization)
        .body(empty())
        .map_err(|error| error.to_string())?;
    let response = sender
        .send_request(request)
        .await
        .map_err(|error| error.to_string())?;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(
            "The supervisor rejected SANDBOX_SUPERVISOR_TOKEN. Check the service token.".into(),
        );
    }
    if !status.is_success() {
        return Err(format!(
            "Supervisor egress report returned HTTP {}.",
            status.as_u16()
        ));
    }
    let report = read_limited(response.into_body(), MAX_REPORT_BYTES).await;
    let report = report.map_err(|error| error.to_string())?;
    Ok(String::from_utf8_lossy(&report).into_owned())
}

pub async fn print_egress_report(env: Env<'_>, port: u16) -> Result<(), String> {
    let token = supervisor_token(env)?;
    let mut authorization = HeaderValue::from_str(&format!("Bearer {}", token.reveal()))
        .map_err(|_| "SANDBOX_SUPERVISOR_TOKEN contains invalid HTTP header characters.")?;
    authorization.set_sensitive(true);
    let report = tokio::time::timeout(LIMIT, report(port, authorization))
        .await
        .map_err(|_| "The operation was aborted due to timeout")??;
    std::io::stdout()
        .write_all(report.as_bytes())
        .map_err(|error| error.to_string())
}
