//! The control service in a computer, which works the screen faster than one command per step.

use std::time::Duration;

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use http::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use rakazo_core::body::{OwnedTask, full, read_limited};
use rakazo_core::failure::Failure;
use rakazo_core::js::number;
use rakazo_core::secrets::Secret;
use serde_json::{Value, json};
use tokio::net::TcpStream;

use crate::actions::{Action, control_timeout_ms, steps};
use crate::computer::create::published_control_port;
use crate::computer::{CONTROL_PORT, endpoint, environment, network_of, text};
use crate::desktop::Layout;
use crate::docker::connect_tcp;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

pub struct Endpoint {
    host: String,
    port: u16,
    token: Secret,
}

pub struct Done {
    pub completed: Value,
    pub observation: Option<Value>,
}

pub enum Attempt {
    Done(Done),
    /// The service was never reached, so no step ran.
    Unavailable,
    /// Steps may have run: they must not run again.
    Failed(Failure),
}

impl Endpoint {
    /// Where an inspected computer takes control requests. On Docker Desktop its own address cannot
    /// be reached, so only the published port counts there.
    pub fn of(info: &Value, via_loopback: bool) -> Option<Self> {
        let token = environment(info)
            .find_map(|entry| entry.strip_prefix("RAKAZO_COMPUTER_CONTROL_TOKEN="))
            .filter(|token| !token.is_empty())?;
        let token = Secret::new(token);
        if via_loopback {
            let port = published_control_port(info)?.parse().ok()?;
            return Some(Self {
                host: "127.0.0.1".into(),
                port,
                token,
            });
        }
        fn address(endpoint: &Value) -> Option<&str> {
            text(endpoint, "/IPAddress").filter(|address| !address.is_empty())
        }
        let own = network_of(info).and_then(|network| address(endpoint(info, network)?));
        let any = || {
            let networks = info.pointer("/NetworkSettings/Networks")?.as_object()?;
            networks.values().find_map(address)
        };
        Some(Self {
            host: own.or_else(any)?.to_owned(),
            port: CONTROL_PORT,
            token,
        })
    }

    async fn ask(&self, stream: TcpStream, body: Bytes) -> Result<(StatusCode, Value), Failure> {
        let lost = || Failure::new("fetch failed");
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| lost())?;
        let _connection = OwnedTask::spawn(async move {
            // A failure reaches the request as its own.
            let _ = connection.await;
        });
        let request = Request::post("/v1/desktop")
            .header(HOST, format!("{}:{}", self.host, self.port))
            .header(AUTHORIZATION, format!("Bearer {}", self.token.reveal()))
            .header(CONTENT_TYPE, "application/json")
            .body(full(body))
            .map_err(|_| lost())?;
        let response = sender.send_request(request).await.map_err(|_| lost())?;
        // The computer can replace its listener; nothing it answers may send the token elsewhere.
        if response.status().is_redirection() {
            return Err(lost());
        }
        let status = response.status();
        let answer = read_limited(response.into_body(), MAX_ANSWER_BYTES).await;
        let answer = answer.map_err(|error| {
            if error.is::<http_body_util::LengthLimitError>() {
                Failure::new(format!("Response body exceeds {MAX_ANSWER_BYTES} bytes"))
            } else {
                Failure::new("terminated")
            }
        })?;
        let answer = String::from_utf8_lossy(&answer);
        Ok((status, crate::computer::create::printed(&answer)?))
    }

    async fn call(
        &self,
        actions: &[Action],
        layout: Layout,
        profile: &str,
        observe: bool,
        settle_ms: f64,
    ) -> Attempt {
        let steps = match steps(actions, layout, profile) {
            Ok(steps) => steps,
            Err(error) => return Attempt::Failed(error),
        };
        let body = json!({
            "steps": steps,
            "display": layout.display(),
            "observe": observe,
            "settleMs": number(settle_ms),
        });
        let connecting = tokio::time::timeout(CONNECT_TIMEOUT, connect_tcp(&self.host, self.port));
        let stream = match connecting.await {
            Err(_) => return Attempt::Unavailable,
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => return unreached(error),
        };
        let (status, answer) = match self.ask(stream, body.to_string().into()).await {
            Ok(answer) => answer,
            Err(error) => return Attempt::Failed(error),
        };
        if !status.is_success() {
            let said = match answer.get("error") {
                None | Some(Value::Null) => "computer control failed".into(),
                Some(Value::String(said)) => said.clone(),
                Some(other) => other.to_string(),
            };
            return Attempt::Failed(Failure::new(said));
        }
        match answer.get("completed") {
            Some(completed @ Value::Number(_)) => Attempt::Done(Done {
                completed: completed.clone(),
                observation: answer
                    .get("observation")
                    .filter(|seen| is_set(seen))
                    .cloned(),
            }),
            _ => Attempt::Failed(Failure::new(
                "computer control returned no completion count",
            )),
        }
    }

    pub async fn run(
        &self,
        actions: &[Action],
        layout: Layout,
        profile: &str,
        observe: bool,
        settle_ms: f64,
    ) -> Attempt {
        let limit = Duration::from_secs_f64(control_timeout_ms(actions, settle_ms) / 1_000.0);
        let call = self.call(actions, layout, profile, observe, settle_ms);
        match tokio::time::timeout(limit, call).await {
            Ok(attempt) => attempt,
            Err(_) => Attempt::Failed(Failure::new("The operation was aborted due to timeout")),
        }
    }
}

/// Only a failure from before the connection opened proves that no step ran.
fn unreached(error: Failure) -> Attempt {
    let before = ["ECONNREFUSED", "ENOTFOUND", "EHOSTUNREACH", "ENETUNREACH"];
    if error
        .code
        .as_deref()
        .is_some_and(|code| before.contains(&code))
    {
        Attempt::Unavailable
    } else {
        Attempt::Failed(Failure::new("fetch failed").caused_by(error))
    }
}

/// What JavaScript counts as true.
fn is_set(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(set) => *set,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SCREEN: Layout = Layout { index: 0 };

    #[test]
    fn finds_the_service_where_it_can_be_reached() {
        let mut info = json!({
            "Config": { "Env": ["RAKAZO_COMPUTER_CONTROL_TOKEN=t"] },
            "HostConfig": { "NetworkMode": "n" },
            "NetworkSettings": {
                "Networks": { "a": { "IPAddress": "10.0.0.1" }, "n": { "IPAddress": "10.0.0.2" } },
                "Ports": { "7070/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "5000" }] },
            },
        });
        let at = |info: &Value, loopback| {
            Endpoint::of(info, loopback).map(|found| format!("{}:{}", found.host, found.port))
        };
        assert_eq!(at(&info, false).as_deref(), Some("10.0.0.2:7070"));
        assert_eq!(at(&info, true).as_deref(), Some("127.0.0.1:5000"));
        info["NetworkSettings"]["Networks"]["n"]["IPAddress"] = "".into();
        assert_eq!(at(&info, false).as_deref(), Some("10.0.0.1:7070"));
        info["NetworkSettings"]["Ports"]["7070/tcp"][0]["HostIp"] = "0.0.0.0".into();
        assert_eq!(at(&info, true), None);
        info["Config"]["Env"] = json!([]);
        assert_eq!(at(&info, false), None);
    }

    async fn answered(answer: &'static str) -> Attempt {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let _service = OwnedTask::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        let endpoint = Endpoint {
            host: "127.0.0.1".into(),
            port,
            token: Secret::new("t"),
        };
        endpoint.run(&[], SCREEN, "/p", true, 0.0).await
    }

    #[tokio::test]
    async fn repeats_steps_only_when_none_ran() {
        let head = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
        let done: &str = Box::leak(format!("{head}{{\"completed\":2}}").into_boxed_str());
        assert!(matches!(answered(done).await, Attempt::Done(done) if done.completed == 2));
        assert!(matches!(answered("").await, Attempt::Failed(_)));
        let moved = "HTTP/1.1 307 x\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\n\r\n";
        assert!(matches!(answered(moved).await, Attempt::Failed(_)));
        let nobody = Endpoint {
            host: "127.0.0.1".into(),
            port: 1,
            token: Secret::new("t"),
        };
        let attempt = nobody.run(&[], SCREEN, "/p", true, 0.0).await;
        assert!(matches!(attempt, Attempt::Unavailable));
    }
}
