//! Sends every line to an Axiom dataset, when one is configured.
//! Mirrors `packages/logging/src/{axiom,axiom-sink}.ts` and the client it uses.

use std::io::Write;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use flate2::Compression;
use flate2::write::GzEncoder;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE};
use http::{HeaderValue, Method, Request, Uri};
use serde_json::{Map, Value};
use url::Url;

use super::bounded::bounded_line;
use super::health::report_sink_error;
use super::outbox::{Limits, Outbox};
use super::{Env, Level, Sink};
use crate::body::{full, read_limited};
use crate::upstream::HttpClient;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_ANSWER: usize = 64 * 1024;

pub struct Axiom(Outbox);

fn edge_host(host: &str) -> bool {
    let label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    host.contains('.') && host.split('.').all(label)
}

fn ingest_url(dataset: &str, edge: &str, edge_url: &str) -> Result<Url, &'static str> {
    const INVALID: &str = "Axiom logging is disabled; AXIOM_EDGE_URL is not a valid URL.";
    let build = |url: &str| Url::parse(url).map_err(|_| INVALID);
    if !edge_url.is_empty() {
        let mut url = build(edge_url)?;
        if url.scheme() != "https" {
            return Err("Axiom logging is disabled; AXIOM_EDGE_URL must use https.");
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("Axiom logging is disabled; AXIOM_EDGE_URL must not include credentials.");
        }
        let path = match url.path().trim_end_matches('/') {
            "" => format!("/v1/ingest/{dataset}"),
            path => path.to_owned(),
        };
        url.set_path(&path);
        return Ok(url);
    }
    if !edge.is_empty() {
        if !edge_host(edge) {
            return Err(
                "Axiom logging is disabled; AXIOM_EDGE must be a hostname such as eu-central-1.aws.edge.axiom.co.",
            );
        }
        return build(&format!("https://{edge}/v1/ingest/{dataset}"));
    }
    build(&format!(
        "https://api.axiom.co/v1/datasets/{dataset}/ingest"
    ))
}

fn gzip(text: &str) -> std::io::Result<Vec<u8>> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text.as_bytes())?;
    encoder.finish()
}

async fn ingest(
    client: &HttpClient,
    uri: &Uri,
    authorization: HeaderValue,
    lines: Vec<String>,
) -> Result<(), String> {
    let body = gzip(&format!("[{}]", lines.join(","))).map_err(|error| error.to_string())?;
    drop(lines);
    let mut request = Request::new(full(body));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = uri.clone();
    let headers = request.headers_mut();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    headers.insert(AUTHORIZATION, authorization);
    let answer = client
        .request(request)
        .await
        .map_err(|_| "the log collector could not be reached".to_owned())?;
    let status = answer.status();
    // Read to its end, so the connection can be used again.
    let _ = read_limited(answer.into_body(), MAX_ANSWER).await;
    if status.is_success() {
        Ok(())
    } else {
        Err(format!(
            "the log collector returned HTTP {}",
            status.as_u16()
        ))
    }
}

impl Axiom {
    pub fn from_env(env: Env, client: &HttpClient) -> Result<Option<Self>, &'static str> {
        let read = |name| {
            env(name)
                .map(|value| value.trim().to_owned())
                .unwrap_or_default()
        };
        let (token, dataset) = (read("AXIOM_TOKEN"), read("AXIOM_DATASET"));
        let (edge, edge_url) = (read("AXIOM_EDGE"), read("AXIOM_EDGE_URL"));
        if token.is_empty() || dataset.is_empty() {
            let partial = [&token, &dataset, &edge, &edge_url]
                .iter()
                .any(|value| !value.is_empty());
            return if partial {
                Err("Axiom logging is disabled; AXIOM_TOKEN and AXIOM_DATASET must both be set.")
            } else {
                Ok(None)
            };
        }
        let url = ingest_url(&dataset, &edge, &edge_url)?;
        let uri: Uri = url
            .as_str()
            .parse()
            .map_err(|_| "Axiom logging is disabled; AXIOM_DATASET is not a dataset name.")?;
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| "Axiom logging is disabled; AXIOM_TOKEN is not a token.")?;
        authorization.set_sensitive(true);
        let target = Arc::new((client.clone(), uri, authorization));
        let limits = Limits {
            batch: 1_000,
            waiting: 10_000,
            linger: Duration::from_secs(1),
        };
        Ok(Some(Self(Outbox::new(limits, move |lines| {
            let target = target.clone();
            async move {
                let (client, uri, authorization) = &*target;
                let sending = ingest(client, uri, authorization.clone(), lines);
                match tokio::time::timeout(TIMEOUT, sending).await {
                    Ok(Ok(())) => {}
                    Ok(Err(message)) => report_sink_error(&message),
                    Err(_) => report_sink_error("the log collector took too long"),
                }
            }
        }))))
    }
}

impl Sink for Axiom {
    fn write(&self, event: &Map<String, Value>, _level: Level) {
        self.0.push(bounded_line(event));
    }

    fn flush(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(self.0.flush())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_ingest_address() {
        let url = |edge, edge_url| ingest_url("logs", edge, edge_url).map(String::from);
        assert_eq!(
            url("", "").unwrap(),
            "https://api.axiom.co/v1/datasets/logs/ingest"
        );
        assert_eq!(
            url("eu.example.com", "").unwrap(),
            "https://eu.example.com/v1/ingest/logs"
        );
        assert_eq!(
            url("x", "https://edge.example.com/").unwrap(),
            "https://edge.example.com/v1/ingest/logs"
        );
        assert_eq!(
            url("", "https://edge.example.com/custom//").unwrap(),
            "https://edge.example.com/custom"
        );
        for (edge, edge_url) in [
            ("https://eu.example.com", ""),
            ("localhost", ""),
            ("", "http://edge.example.com"),
            ("", "https://user:fixture@edge.example.com"),
            ("", "nonsense"),
        ] {
            assert!(url(edge, edge_url).is_err());
        }
    }
}
