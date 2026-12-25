//! Decides who answers a request: a procedure ported here, or the TypeScript API.

use std::sync::Arc;

use http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, COOKIE, HOST, RETRY_AFTER,
    USER_AGENT,
};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use hyper::body::{Body as HttpBody, Bytes, Incoming};
use rakazo_contract::rpc::Refusal;
use rakazo_contract::value::Value;
use rakazo_core::answer::{read_body, refuse, text};
use rakazo_core::body::{Body, BoxError, boxed, full};
use rakazo_core::forward::{CalledBy, Forwarder, Unanswered};
use rakazo_core::headers::{joined, wants_upgrade};
use rakazo_core::logging::request::{Answer, logged_unless};
use rakazo_core::logging::{Logger, enrich};
use rakazo_core::serve::{Aborted, Peer};
use rakazo_core::upstream::HttpClient;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::auth::audit::Caller;
use crate::auth::native_app::NativeApp;
use crate::auth::session::{Identity, Member, Sessions};
use crate::config::Settings;
use crate::http::client_build::{Minimums, SERVER_BUILD_HEADER, describe};
use crate::http::client_ip::ClientIp;
use crate::http::origins::Origins;
use crate::http::plain::{self, Route};
use crate::rpc::error::{RETRY_SECONDS, hit_outage, is_outage};
use crate::rpc::{Reply, Rpc, Sent, Services};

const RPC: &str = "/rpc/";
const ROUTE: &str = "/rpc/*";

enum Ported {
    Procedure(String),
    Plain(Route),
}

pub struct App {
    log: Logger,
    tasks: TaskTracker,
    upstream: Forwarder,
    rpc: Rpc,
    sessions: Sessions,
    origins: Origins,
    client_ip: ClientIp,
    minimums: Minimums,
    web_build: Option<HeaderValue>,
    request_bytes: usize,
    too_large: String,
}

/// The one value of a header that may come once.
fn once(headers: &HeaderMap, name: http::HeaderName) -> bool {
    headers.get_all(name).iter().count() <= 1
}

impl App {
    pub fn new(
        settings: Settings,
        client: HttpClient,
        services: Arc<Services>,
        tasks: TaskTracker,
    ) -> Result<Self, String> {
        let web_build = settings
            .web_build
            .map(|build| HeaderValue::from_str(&build));
        Ok(Self {
            log: services.log.clone(),
            tasks,
            upstream: Forwarder {
                client,
                target: settings.upstream,
                keep_host: true,
            },
            rpc: Rpc::new(services)?,
            sessions: Sessions::new(
                settings.auth_secret,
                &settings.auth_url,
                settings.verified_only,
            ),
            origins: settings.origins,
            client_ip: settings.client_ip,
            minimums: settings.minimums,
            web_build: web_build.transpose().map_err(|error| error.to_string())?,
            request_bytes: settings.request_bytes,
            too_large: settings.too_large,
        })
    }

    /// What a request asks for, when it is ported. One that says anything twice is left to Node, which
    /// has its own way to choose.
    fn ported(&self, request: &Request<Incoming>) -> Option<Ported> {
        let headers = request.headers();
        let plain = [HOST, COOKIE, AUTHORIZATION, CONTENT_TYPE]
            .into_iter()
            .all(|name| once(headers, name));
        let (method, path) = (request.method(), request.uri().path());
        if !plain {
            return None;
        }
        let Some(path) = path.strip_prefix(RPC) else {
            return Route::of(&self.rpc.services, method, path).map(Ported::Plain);
        };
        let ported = *method == Method::POST && self.rpc.is_ported(path);
        ported.then(|| Ported::Procedure(path.to_owned()))
    }

    async fn forward<B>(&self, caller: &Caller, request: Request<B>) -> Response<Body>
    where
        B: HttpBody<Data = Bytes> + Send + Unpin + 'static,
        B::Error: Into<BoxError>,
    {
        let url = request.uri().path_and_query();
        let url = url.map_or_else(|| "/".to_owned(), ToString::to_string);
        let answered = match CalledBy::address(self.client_ip.header().clone(), caller.ip) {
            Some(called_by) => self.upstream.forward(&url, request, called_by).await,
            None => Err(Unanswered::Unreachable),
        };
        answered.unwrap_or_else(|unanswered| {
            if unanswered == Unanswered::Unreachable {
                self.log.warn("api upstream unreachable", &[]);
            }
            unanswered.respond()
        })
    }

    /// Answers a ported procedure, or gives the request back when its session is not for this
    /// server to decide on or what it asks for is not ported yet.
    async fn rpc(
        &self,
        path: &str,
        caller: &Caller,
        request: Request<Incoming>,
    ) -> Result<Answer, Box<Request<Body>>> {
        let headers = request.headers().clone();
        describe(&headers);
        enrich("rpc.procedure", path);
        let answered = |response| Answer {
            response,
            route: Some(ROUTE),
            thrown: None,
        };
        let mut answer = if self.minimums.refuse(&headers) {
            answered(outdated())
        } else if self.origins.cross_site_cookies(&headers) {
            answered(refuse(
                StatusCode::FORBIDDEN,
                "Request origin is not allowed.",
            ))
        } else {
            let services = &self.rpc.services;
            match self.sessions.identify(&services.db, &headers).await {
                Ok(Identity::Undecided) => {
                    let own = request.map(boxed);
                    return Err(own.into());
                }
                Ok(Identity::Stranger) => answered(respond(Rpc::stranger())),
                Ok(Identity::Member(member)) => {
                    answered(self.member(path, member, caller, request).await?)
                }
                Err(error) => {
                    let response = if is_outage(services, &error) {
                        text(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable")
                    } else {
                        let status = StatusCode::INTERNAL_SERVER_ERROR;
                        text(status, "Internal Server Error")
                    };
                    Answer {
                        thrown: Some(error.into()),
                        ..answered(response)
                    }
                }
            }
        };
        let own = answer.response.headers_mut();
        if hit_outage() {
            own.insert(RETRY_AFTER, HeaderValue::from_static(RETRY_SECONDS));
        }
        if let Some(build) = &self.web_build {
            own.insert(SERVER_BUILD_HEADER, build.clone());
        }
        own.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        self.origins.allow(&headers, own);
        Ok(answer)
    }

    async fn member(
        &self,
        path: &str,
        member: Member,
        caller: &Caller,
        request: Request<Incoming>,
    ) -> Result<Response<Body>, Box<Request<Body>>> {
        let (head, body) = request.into_parts();
        let read = read_body(&head.headers, body, self.request_bytes, &self.too_large);
        let body = match read.await {
            Ok(body) => body,
            Err(response) => return Ok(response),
        };
        enrich("user.id", member.actor.user_id.as_str());
        enrich("space.id", member.actor.space_id.as_str());
        let content_type = joined(&head.headers, CONTENT_TYPE);
        let sent = Sent {
            content_type: content_type.as_deref(),
            disposition: head.headers.contains_key(CONTENT_DISPOSITION),
            body: &body,
        };
        if self.rpc.leaves(path, &sent) {
            return Err(Request::from_parts(head, full(body)).into());
        }
        let Some(reply) = self.rpc.call(path, member, caller, sent).await else {
            return Err(Request::from_parts(head, full(body)).into());
        };
        // A request that went through reached the database, so any outage is over.
        if reply.status < 500 {
            self.rpc.services.outage.succeeded();
        }
        Ok(respond(reply))
    }
}

fn respond(reply: Reply) -> Response<Body> {
    let mut response = Response::new(full(reply.body));
    *response.status_mut() =
        StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let json = HeaderValue::from_static("application/json");
    response.headers_mut().insert(CONTENT_TYPE, json);
    response
}

fn outdated() -> Response<Body> {
    let status = 426;
    respond(Reply {
        status,
        body: Refusal {
            code: "CLIENT_UPDATE_REQUIRED",
            status,
            message: "Update required",
            data: Value::Undefined,
        }
        .encode(),
    })
}

pub async fn answer(
    app: Arc<App>,
    peer: Arc<Peer>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    if request.method() == Method::CONNECT {
        return Err(Aborted);
    }
    let headers = request.headers();
    let caller = Caller {
        ip: app.client_ip.resolve(peer.remote, headers).await,
        user_agent: joined(headers, USER_AGENT),
        app: NativeApp::of(headers),
    };
    if wants_upgrade(headers) {
        let url = request.uri().path_and_query();
        let url = url.map_or_else(|| "/".to_owned(), ToString::to_string);
        let called_by = CalledBy::address(app.client_ip.header().clone(), caller.ip);
        let called_by = called_by.ok_or(Aborted)?;
        let upstream = &app.upstream;
        let joined = upstream.forward_socket(&url, request, called_by, &app.tasks, &peer.kill);
        return joined.await;
    }
    let Some(ported) = app.ported(&request) else {
        return Ok(app.forward(&caller, request).await);
    };
    // A change that has begun is finished, audited and signalled, even when the client leaves.
    let gone = CancellationToken::new();
    let _leaves = gone.clone().drop_guard();
    let tasks = app.tasks.clone();
    let work = tasks.spawn(async move {
        let (method, headers) = (request.method().clone(), request.headers().clone());
        let work = async {
            match ported {
                Ported::Procedure(path) => Box::pin(app.rpc(&path, &caller, request)).await,
                Ported::Plain(route) => {
                    let App {
                        rpc,
                        sessions,
                        origins,
                        ..
                    } = &*app;
                    let services = &rpc.services;
                    let work = plain::answer(services, sessions, origins, route, &caller, request);
                    Box::pin(work).await
                }
            }
        };
        match logged_unless(&app.log, method, &headers, &gone, work).await {
            Ok(response) => response,
            Err(request) => app.forward(&caller, *request).await,
        }
    });
    work.await.map_err(|_| Aborted)
}
