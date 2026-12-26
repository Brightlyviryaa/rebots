//! Signs in to the tool servers named one a line, so that `parity/sign-ins.mjs` can compare what
//! comes of it with TypeScript's.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::VecDeque;
use std::io::{BufRead, stdin};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::egress::Proxies;
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::js;
use rakazo_core::logging::{Fields, Level, Logger, scope};
use rakazo_core::upstream::Trust;
use rakazo_mcp::network::Network;
use rakazo_mcp::oauth::default_clients::Clients;
use rakazo_mcp::oauth::endpoint::INVALID_GRANT;
use rakazo_mcp::oauth::exchange::{Exchange, drop_other_client, needs, renewed, waits_for_grant};
use rakazo_mcp::oauth::material::{Grant, GrantKey, Material, Merge, now};
use rakazo_mcp::oauth::sign_in::{Defer, Settings, SignIn, Store, Work};
use rakazo_mcp::oauth::{CREDENTIAL, needs_client, secrets};
use rakazo_mcp::session::Transport;
use rakazo_mcp::session::{Client, Server, Session};
use rakazo_mcp::settings;
use rakazo_mcp::tools::Limits;
use serde_json::{Value, json};
use url::Url;

fn shown(failure: &Failure) -> Value {
    json!({
        "name": match failure.kind {
            Kind::Named(name) => name,
            _ => "Error",
        },
        "message": failure.message,
        "code": failure.code,
        "status": failure.status,
    })
}

fn material(value: &Value) -> Material {
    Material::read(&value.to_string())
}

fn written(material: &Material) -> Value {
    serde_json::from_str(&material.written()).unwrap()
}

fn grant(value: &Value) -> Grant {
    Grant::of(value.as_object())
}

fn told(grant: Grant) -> Value {
    json!({ "tokens": grant.tokens, "obtainedAt": grant.obtained_at })
}

struct Kept {
    said: Vec<Value>,
    answers: VecDeque<Value>,
    now: Material,
}

struct Memory {
    kept: Arc<Mutex<Kept>>,
    renews: bool,
    endpoint: Option<String>,
    defaults: Arc<Clients>,
    network: Network,
}

impl Store for Memory {
    fn keep(&self, material: Material, seen: Option<GrantKey>) -> Work<Option<Grant>> {
        let kept = self.kept.clone();
        Box::pin(async move {
            let mut kept = kept.lock().unwrap();
            let seen = match seen {
                Some(key) => json!([key]),
                None => json!([]),
            };
            kept.said
                .push(json!({ "material": written(&material), "seen": seen }));
            let answer = kept.answers.pop_front().unwrap_or_default();
            if answer == "refuse" {
                return Err(Failure::named(CREDENTIAL, "no longer"));
            }
            if answer == "fail" {
                return Err(Failure::new("disk full"));
            }
            kept.now = material;
            Ok((!answer.is_null()).then(|| grant(&answer)))
        })
    }

    fn renews(&self) -> bool {
        self.renews
    }

    fn renew(&self, held: String) -> Work<Grant> {
        let kept = self.kept.clone();
        let (endpoint, defaults) = (self.endpoint.clone(), self.defaults.clone());
        let network = self.network.clone();
        Box::pin(async move {
            let stored = kept.lock().unwrap().now.clone();
            let endpoint = endpoint.as_deref();
            let renewed = renewed(&stored, &held, endpoint, (&defaults, true), network).await;
            match renewed {
                Ok(tokens) => Ok(Grant {
                    tokens: Some(tokens),
                    obtained_at: Some(now().into()),
                }),
                Err(failure) if failure.is(INVALID_GRANT) => Ok(Grant::default()),
                Err(failure) => Err(failure),
            }
        })
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

async fn step(
    step: &Value,
    case: &Value,
    sign_in: &Arc<SignIn>,
    network: &Network,
    defaults: &Clients,
) -> Result<Value, Failure> {
    let endpoint = text(&case["endpoint"]);
    let url = |address: &str| Url::parse(address).unwrap();
    let held = sign_in.material();
    let target = endpoint.clone().or_else(|| text(&case["issuer"]));
    let target = url(&target.unwrap());
    let kind = step["do"].as_str().unwrap();
    let is_end = step["code"].is_string();
    match kind {
        "begin" | "finish" | "issuer" => {
            let begins = !is_end;
            let mut own = if begins { held } else { Material::default() };
            if endpoint.is_none() {
                own.fields.shift_remove("secret");
                own.fields.shift_remove("headers");
            }
            let falls_back = !begins || case["fallsBack"] != false;
            let more = defaults.secrets();
            let exchange = Exchange::new(&target, &own, more, network.clone(), falls_back)?;
            let code = step["code"].as_str();
            if let Some(stored) = step.get("stored") {
                let stored = material(stored);
                sign_in.adopts(stored.client());
                sign_in.completes(waits_for_grant(&stored, sign_in.registered().as_ref()));
            }
            let done = match kind {
                "begin" => exchange.begin(sign_in).await,
                "finish" => exchange.finish(sign_in, code.unwrap()).await,
                _ => exchange.at_issuer(sign_in, target.as_str(), code).await,
            };
            let failure = match done {
                Ok(()) => return Ok(json!("done")),
                Err(failure) => failure,
            };
            if sign_in.leads_to().is_some() && begins {
                return Ok(json!("sent"));
            }
            let said = shown(&failure);
            let needs_client = needs_client(&failure);
            let public = exchange.explained(sign_in, failure, "Could not sign in");
            Ok(json!({
                "said": said,
                "public": shown(&public),
                "needsClient": needs_client,
                "refusedRedirect": exchange.refused_redirect(),
                "refusedRegistration": exchange.refused_registration(sign_in),
            }))
        }
        "token" => {
            let token = sign_in.token().await;
            Ok(json!(token.map(|token| token.reveal().to_owned())))
        }
        "refused" => sign_in.replace_refused().await.map(|()| json!("done")),
        "twice" => {
            let (one, other) = tokio::join!(sign_in.token(), sign_in.token());
            Ok(json!(
                [one, other].map(|it| it.map(|it| it.reveal().to_owned()))
            ))
        }
        "session" => {
            let headers = secrets::headers(&held);
            let server = Server {
                url: endpoint.as_deref().unwrap(),
                transport: match case["transport"].as_str() {
                    Some("sse") => Transport::Events,
                    _ => Transport::Streamable,
                },
                headers: &headers,
                sign_in: Some(sign_in.clone()),
                local_credentials: true,
            };
            let client = Client {
                name: "rakazo",
                asks: false,
            };
            let limit = Duration::from_secs(5);
            let session = Session::connect(server, client, network.clone(), limit).await?;
            let tools = session.tools(Limits::from_env(&|_| None)).await?;
            // The stream beside may still be signing in.
            tokio::time::sleep(Duration::from_millis(300)).await;
            Ok(json!(
                tools.iter().map(|tool| &tool.name).collect::<Vec<_>>()
            ))
        }
        "needs" => {
            let needs = needs(endpoint.as_deref().unwrap(), defaults, network.clone()).await;
            Ok(json!({ "oauthClientRequired": needs.client, "authorizationServer": needs.server }))
        }
        _ => Err(Failure::new(format!("unknown step {kind}"))),
    }
}

async fn run(case: &Value, log: Logger) -> Value {
    let own = log.clone();
    let network = Network {
        trust: Trust::from_env(&|name| std::env::var(name).ok()).unwrap().0,
        proxies: Arc::new(Proxies::default()),
        allow_private: case["allowPrivate"] != false,
        log: log.clone(),
        refused: Arc::new(move |failure| {
            let what = json!({ "host": failure.code, "reason": failure.message });
            let kind = Value::from("egress.refused");
            let fields = [
                ("security.event.type", kind),
                ("security.event.metadata", what),
            ];
            log.warn("security.event", &fields);
        }),
    };
    let defaults = case["defaults"].to_string();
    let defaults = Arc::new(Clients::parse(&defaults, "defaults").unwrap());
    let mut held = material(&case["material"]);
    let redirect = text(&case["redirect"]);
    let has_dropped = redirect
        .as_deref()
        .is_some_and(|redirect| case["drops"] == true && drop_other_client(&mut held, redirect));
    let endpoint = text(&case["endpoint"]);
    let answers = case["answers"].as_array().cloned().unwrap_or_default();
    let kept = Arc::new(Mutex::new(Kept {
        said: Vec::new(),
        answers: answers.into(),
        now: material(case.get("stored").unwrap_or(&case["material"])),
    }));
    let store = Memory {
        kept: kept.clone(),
        renews: case["renews"] != false,
        endpoint: endpoint.clone(),
        defaults: defaults.clone(),
        network: network.clone(),
    };
    let settings = Settings {
        redirect,
        state: text(&case["state"]),
        asks_person: case["asksPerson"] == true,
        another_account: case["anotherAccount"] == true,
        allow_private: network.allow_private,
        defaults: defaults.clone(),
        endpoint,
        defer: match case["defer"].as_str() {
            _ if has_dropped => Defer::All,
            Some("all") => Defer::All,
            Some("pre-grant") => Defer::BeforeGrant,
            _ => Defer::Nothing,
        },
    };
    let sign_in = Arc::new(SignIn::new(held, Arc::new(store), settings, own));
    let mut steps = Vec::new();
    for one in case["steps"].as_array().unwrap() {
        let done = step(one, case, &sign_in, &network, &defaults).await;
        steps.push(done.unwrap_or_else(|failure| json!({ "error": shown(&failure) })));
    }
    let said = std::mem::take(&mut kept.lock().unwrap().said);
    json!({
        "steps": steps,
        "kept": said,
        "leadsTo": sign_in.leads_to().map(String::from),
        "held": written(&sign_in.material()),
        "usesDefault": sign_in.uses_default(),
    })
}

/// What the parts that ask nobody make of a material.
fn read(case: &Value) -> Value {
    let (stored, new) = (material(&case["stored"]), material(&case["new"]));
    let seen = case["seen"].as_array().map(|seen| text(&seen[0]));
    let how = Merge {
        seen: seen.as_ref(),
        over_none: case["overNone"] == true,
        ends_others: case["endsOthers"] == true,
    };
    let (known, unknown) = secrets::references(case["text"].as_str().unwrap());
    let merged = match stored.clone().merged(&new, how) {
        Ok(merged) => json!({
            "stored": merged.material.holds_credential() || merged.material.generation() > 0,
            "material": written(&merged.material),
            "kept": merged.kept.map(told),
        }),
        Err(failure) => json!({ "error": shown(&failure) }),
    };
    json!({
        "secrets": secrets::of(&stored),
        "references": { "fields": known, "unknown": unknown },
        "waits": waits_for_grant(&stored, new.registered()),
        "merged": merged,
    })
}

/// What an update makes of what is kept.
fn change(case: &Value) -> Value {
    let settings = settings::Settings::read(case["entered"].as_object().unwrap());
    let kept = material(&case["stored"]);
    let (moves, changes_command) = (case["moves"] == true, case["changesCommand"] == true);
    let update = settings.update(&kept, moves, changes_command);
    let now = settings::Now {
        transport: case["now"]["transport"].as_str().unwrap(),
        command: case["now"]["command"].as_str(),
    };
    let (env, files) = settings.given();
    let has_client = matches!(settings.client, settings::Client::Given(_));
    json!({
        "update": match &update {
            settings::Update::Keep => json!({ "action": "keep" }),
            settings::Update::Store(next) => json!({ "action": "store", "material": written(next) }),
        },
        "moves": settings.moves(&now, &kept, &update, moves),
        "new": settings.material().as_ref().map(written),
        "wrong": settings::wrong_references(&env, &files, has_client),
    })
}

#[tokio::main]
async fn main() {
    let log = Logger::to_sink("parity", |line| println!("{{\"log\":{line}}}"));
    let log = log.from_level(Level::Debug);
    let mut running = tokio::task::JoinSet::new();
    for line in stdin().lock().lines() {
        // What has ended would otherwise stay until the last one has.
        while running.try_join_next().is_some() {}
        let case: Value = js::parse_json(&line.unwrap()).unwrap();
        let log = log.clone();
        let mut fields = Fields::default();
        let bindings = [("scenario", case["name"].clone()), ("user.id", "u".into())];
        let bindings = bindings.map(|(key, value)| (key.to_owned(), value));
        fields.bindings.extend(bindings);
        running.spawn(scope(fields, async move {
            let answer = match case["steps"].is_array() {
                true => run(&case, log).await,
                false if case["entered"].is_object() => change(&case),
                false => read(&case),
            };
            println!("{}", json!({ "done": case["name"], "answer": answer }));
        }));
    }
    while running.join_next().await.is_some() {}
}
