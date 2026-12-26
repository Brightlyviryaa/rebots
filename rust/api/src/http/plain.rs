//! Routes outside of `/rpc`: which are ported, who may use them, and how a failure is told.

use std::sync::Arc;

use http::header::RETRY_AFTER;
use http::{HeaderValue, Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use rakazo_core::answer::{refuse, text};
use rakazo_core::body::{Body, boxed};
use rakazo_core::failure::Failure;
use rakazo_core::js::decode_component;
use rakazo_core::logging::request::Answer;
use rakazo_core::logging::{Level, enrich};

use super::client_build::describe;
use super::origins::Origins;
use super::{artifacts, avatars};
use crate::auth::audit::Caller;
use crate::auth::session::{Identity, Member, Presenter, Sessions};
use crate::rpc::error::{Error, RETRY_SECONDS, is_outage};
use crate::rpc::{Call, Services};
use crate::spaces::paused;

const ARTIFACTS: &str = "/api/artifacts";

pub enum Route {
    File(File),
    Avatar(avatars::Asked),
}

/// What is done with a member's file.
pub enum File {
    Upload,
    Download(String),
}

impl Route {
    pub fn of(services: &Services, method: &Method, path: &str) -> Option<Self> {
        if *method == Method::GET
            && let Some(asked) = avatars::Asked::of(path)
        {
            return Some(Self::Avatar(asked));
        }
        let rest = path.strip_prefix(ARTIFACTS)?;
        if services.site.object_storage {
            return None;
        }
        if *method == Method::POST && rest.is_empty() {
            return Some(Self::File(File::Upload));
        }
        let id = rest.strip_prefix('/')?;
        let one = *method == Method::GET && !id.is_empty() && !id.contains('/');
        one.then(|| {
            let id = decode_component(id).unwrap_or(id.into());
            Self::File(File::Download(id.into_owned()))
        })
    }

    fn template(&self) -> &'static str {
        match self {
            Self::File(File::Upload) => ARTIFACTS,
            Self::File(File::Download(_)) => "/api/artifacts/:artifactId",
            Self::Avatar(_) => avatars::ROUTE,
        }
    }
}

impl File {
    fn action(&self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download(_) => "download",
        }
    }

    async fn run(
        &self,
        services: &Arc<Services>,
        member: Member,
        caller: &Caller,
        request: Request<Incoming>,
    ) -> Result<Response<Body>, Error> {
        enrich("user.id", member.actor.user_id.as_str());
        enrich("space.id", member.actor.space_id.as_str());
        if member.space_paused {
            let refused = paused();
            if let Error::Client(error) = &refused {
                let failure = Failure::new(&error.message).with_code(error.code);
                let message = "session refused: space paused";
                services.log.emit(Level::Warn, message, Some(&failure), &[]);
            }
            return Err(refused);
        }
        let call = Call::of(services, member, caller);
        match self {
            Self::Upload => artifacts::upload(&call, request).await,
            Self::Download(id) => {
                artifacts::download(&call, id, request.uri(), request.headers()).await
            }
        }
    }
}

fn unavailable() -> Response<Body> {
    let mut response = text(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
    let wait = HeaderValue::from_static(RETRY_SECONDS);
    response.headers_mut().insert(RETRY_AFTER, wait);
    response
}

/// What the caller is told of a failure, and the failure when it is the database that is down.
fn failed(services: &Services, action: &str, error: Error) -> (Response<Body>, Option<Failure>) {
    let failure = match error {
        Error::Database(error) if is_outage(services, &error) => {
            return (unavailable(), Some(error.into()));
        }
        Error::Missing | Error::NotFound(_) => {
            return (refuse(StatusCode::NOT_FOUND, "Not found"), None);
        }
        Error::Client(error) => {
            let message = format!("artifact {action} refused");
            let failure = Failure::new(&error.message).with_code(error.code);
            services
                .log
                .emit(Level::Warn, &message, Some(&failure), &[]);
            let status = StatusCode::from_u16(error.kind.status());
            let status = status.unwrap_or(StatusCode::BAD_REQUEST);
            return (refuse(status, &error.message), None);
        }
        other => other.into_failure(),
    };
    if failure.code.as_deref() == Some("ENOENT") {
        return (refuse(StatusCode::NOT_FOUND, "Not found"), None);
    }
    let message = format!("artifact {action} failed");
    services.log.error(&message, &failure, &[]);
    let message = format!("Attachment {action} failed.");
    let status = StatusCode::INTERNAL_SERVER_ERROR;
    (refuse(status, &message), None)
}

/// The same for a route that has no words of its own for a failure.
fn crashed(services: &Services, error: Error) -> (Response<Body>, Option<Failure>) {
    let response = match error {
        Error::Database(error) if is_outage(services, &error) => {
            return (unavailable(), Some(error.into()));
        }
        _ => text(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"),
    };
    (response, Some(error.into_failure()))
}

/// Answers a ported route, or gives the request back when its session is not for this server to
/// decide on.
pub async fn answer(
    services: &Arc<Services>,
    sessions: &Sessions,
    origins: &Origins,
    route: Route,
    caller: &Caller,
    request: Request<Incoming>,
) -> Result<Answer, Box<Request<Body>>> {
    let headers = request.headers().clone();
    describe(&headers);
    let template = Some(route.template());
    let (mut response, thrown) = match route {
        Route::Avatar(asked) => {
            let user = match sessions.person(&services.db, &headers).await {
                Ok(Presenter::Undecided) => return Err(request.map(boxed).into()),
                Ok(Presenter::Stranger) => Ok(None),
                Ok(Presenter::Person(person)) => Ok(Some(person.user_id)),
                Err(error) => Err(error.into()),
            };
            let done = match user {
                Ok(user) => avatars::answer(services, user.as_deref(), &asked, &headers).await,
                Err(error) => Err(error),
            };
            done.map_or_else(|error| crashed(services, error), |done| (done, None))
        }
        Route::File(file) => {
            let foreign = match file {
                File::Upload => origins.cross_site_cookies(&headers),
                File::Download(_) => origins.cross_site_get(&headers),
            };
            let done = if foreign {
                let message = "Request origin is not allowed.";
                Ok(refuse(StatusCode::FORBIDDEN, message))
            } else {
                match sessions.identify(&services.db, &headers).await {
                    Ok(Identity::Undecided) => return Err(request.map(boxed).into()),
                    Ok(Identity::Stranger) => Ok(refuse(StatusCode::UNAUTHORIZED, "Unauthorized")),
                    Ok(Identity::Member(member)) => {
                        file.run(services, member, caller, request).await
                    }
                    Err(error) => Err(error.into()),
                }
            };
            done.map_or_else(
                |error| failed(services, file.action(), error),
                |done| (done, None),
            )
        }
    };
    origins.allow(&headers, response.headers_mut());
    Ok(Answer {
        response,
        route: template,
        thrown,
    })
}
