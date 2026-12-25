//! The service next to this server that updates it. Mirrors
//! `apps/api/src/updater/updater-client.ts`.

use std::time::Duration;

use http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use http::{Method, Request, Uri};
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::{Body, empty, full};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::fetch;
use rakazo_core::js::{parse_json, trim};
use rakazo_core::logging::Level;

use crate::config::Updater;
use crate::rpc::Services;
use crate::rpc::error::Error;

const STATUS: Duration = Duration::from_secs(5);
const PLAN: Duration = Duration::from_secs(30);
const APPLY: Duration = Duration::from_secs(10);
const MAX_ANSWER: usize = 512 * 1024;
/// What this server is updated to.
const OFFICIAL_MAIN: &str =
    r#"{"repoUrl":"https://github.com/elie222/rakazo","branch":"main","channel":"main"}"#;

fn unavailable(message: impl Into<String>, cause: Failure) -> Error {
    Error::upstream(ClientError::new(Kind::ServiceUnavailable, message), cause)
}

fn request(
    updater: &Updater,
    path: &str,
    asked: Option<&'static str>,
) -> Result<Request<Body>, Failure> {
    let uri = format!("{}{path}", updater.url).parse::<Uri>();
    let token = HeaderValue::from_str(&format!("Bearer {}", updater.token.reveal()));
    let mut request = Request::new(asked.map_or_else(empty, full));
    *request.uri_mut() = uri.map_err(|error| Failure::of(&error))?;
    let mut token = token.map_err(|error| Failure::of(&error))?;
    token.set_sensitive(true);
    request.headers_mut().insert(AUTHORIZATION, token);
    if asked.is_some() {
        *request.method_mut() = Method::POST;
        let json = HeaderValue::from_static("application/json");
        request.headers_mut().insert(CONTENT_TYPE, json);
    }
    Ok(request)
}

/// Asks the updater, with a body where it is to do something.
async fn ask(
    services: &Services,
    path: &str,
    asked: Option<&'static str>,
    limit: Duration,
) -> Result<Value, Error> {
    let Some(updater) = &services.site.updater else {
        let message = "Server updates are not enabled.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    };
    let unreachable = |cause| unavailable("Could not reach the updater sidecar.", cause);
    let request = request(updater, path, asked).map_err(unreachable)?;
    let answer = fetch(&services.client, request, limit, MAX_ANSWER);
    let answer = answer.await.map_err(unreachable)?;
    let body = answer.body.and_then(|body| {
        parse_json(&String::from_utf8_lossy(&body)).map_err(|error| Failure::of(&error))
    });
    if answer.status.is_success() {
        let unreadable = "The updater sidecar returned an unreadable response.";
        return body.map_err(|cause| unavailable(unreadable, cause));
    }
    let said = body.unwrap_or_default();
    let said = said
        .at("error")
        .as_str()
        .map(trim)
        .filter(|said| !said.is_empty());
    if answer.status.is_client_error() {
        let said = said.unwrap_or("The updater refused the request.");
        return Err(ClientError::new(Kind::BadRequest, said).into());
    }
    let said = said.unwrap_or("The updater sidecar returned an error.");
    let answered = format!("the updater answered HTTP {}", answer.status.as_u16());
    Err(unavailable(said, Failure::new(answered)))
}

/// Whether the updater is new enough to be started from the app.
fn is_supported(state: &Value) -> bool {
    let can = |name| *state.at("capabilities").at(name) == Value::Bool(true);
    can("mainChannel") && can("asyncApply")
}

async fn require_supported(services: &Services) -> Result<(), Error> {
    if is_supported(&ask(services, "/state", None, STATUS).await?) {
        return Ok(());
    }
    let message = "Update the updater sidecar before using UI-triggered updates.";
    Err(ClientError::new(Kind::BadRequest, message).into())
}

fn text(value: &Value) -> Value {
    value.as_str().into()
}

fn is_true(value: &Value) -> Value {
    (*value == Value::Bool(true)).into()
}

pub async fn status(services: &Services) -> Result<Value, Error> {
    let state = match ask(services, "/state", None, STATUS).await {
        _ if services.site.updater.is_none() => Value::Null,
        // It can be gone while it updates. A refusal is for the admin to see.
        Err(Error::Upstream(both)) => {
            let (told, cause) = *both;
            let failure = Failure::new(told.message).with_code(told.code);
            let message = "Could not read updater sidecar state";
            let failure = failure.caused_by(cause);
            services.log.emit(Level::Warn, message, Some(&failure), &[]);
            Value::Null
        }
        state => state?,
    };
    let state = if is_supported(&state) {
        state
    } else {
        Value::Null
    };
    let last = services.contract.shape("updater/run", state.at("lastRun"));
    let status: Object = [
        ("available", Value::from(!state.is_nullish())),
        ("running", is_true(state.at("running"))),
        ("currentTag", text(state.at("currentTag"))),
        ("previousTag", text(state.at("previousTag"))),
        ("revision", services.site.revision.clone().into()),
        ("lastRun", last.unwrap_or(Value::Null)),
    ]
    .into_iter()
    .collect();
    Ok(status.into())
}

pub async fn check(services: &Services) -> Result<Value, Error> {
    require_supported(services).await?;
    let plan = ask(services, "/plan", Some(OFFICIAL_MAIN), PLAN).await?;
    let plan: Object = [
        ("upToDate", is_true(plan.at("upToDate"))),
        ("currentTag", text(plan.at("currentTag"))),
        ("targetTag", text(plan.at("targetTag"))),
        ("targetCommit", text(plan.at("targetCommit"))),
        (
            "reason",
            plan.at("reason").as_str().unwrap_or_default().into(),
        ),
    ]
    .into_iter()
    .collect();
    Ok(plan.into())
}

pub async fn apply(services: &Services) -> Result<Value, Error> {
    require_supported(services).await?;
    ask(services, "/apply?async=1", Some(OFFICIAL_MAIN), APPLY).await?;
    let started: Object = [("started", true)].into_iter().collect();
    Ok(started.into())
}
