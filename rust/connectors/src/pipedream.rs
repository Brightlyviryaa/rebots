//! Apps connected through Pipedream. Mirrors
//! `packages/adapters/src/providers/integration/pipedream/pipedream-connector.ts`.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::{join_all, try_join_all};
use http::{HeaderMap, Method};
use percent_encoding::utf8_percent_encode;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::TOO_LONG;
use rakazo_core::js::{COMPONENT, parse_json};
use rakazo_core::logging::Logger;
use rakazo_core::upstream::HttpClient;
use rakazo_mcp::address::inspect;
use rakazo_mcp::apis::settings::set_query;
use rakazo_mcp::failure::{said, sanitize};
use rakazo_mcp::network::Network;
use rakazo_mcp::session::Session;
use rakazo_mcp::tools::Limits as ToolLimits;
use serde_json::{Value, json};
use tokio::time::Instant;
use url::form_urlencoded::Serializer;

use crate::accounts::{Connection, Tool, actor_id, approved};
use crate::http::{Asked, Limits, ask, header, is_over, late};
use crate::kept::{Kept, Old};
use crate::provider::{Begun, Unrevoked, matching};
use crate::reading::{identity, list, owned, pages, secure, text};
use crate::{App, Context};

const ADDRESS: &str = "https://api.pipedream.com";
const TOOLS: &str = "https://remote.mcp.pipedream.net/v3";
const NAME: &str = "pipedream";
const DIRECTORY: Duration = Duration::from_secs(10 * 60);
const ANSWER: Duration = Duration::from_secs(30);
const MOST_BYTES: usize = 2 * 1024 * 1024;
const MOST_APPS: usize = 5_000;
const MOST_APP_PAGES: usize = 100;
const MOST_ACCOUNT_PAGES: usize = 20;
/// How long before its end a token is not used any more.
const EARLY: f64 = 60.0;
const MAILBOX: &str = "https://gmail.googleapis.com/gmail/v1/users/me/profile";

#[derive(Clone)]
pub struct Settings {
    pub client: String,
    pub secret: String,
    pub project: String,
    pub is_production: bool,
    /// By which people are told apart without naming them.
    pub identity: String,
}

impl Settings {
    fn environment(&self) -> &'static str {
        match self.is_production {
            true => "production",
            false => "development",
        }
    }
}

struct Account {
    id: String,
    works: bool,
    app: Option<String>,
}

pub struct Pipedream {
    http: HttpClient,
    settings: Settings,
    log: Logger,
    token: Kept<String>,
    directory: Kept<Vec<App>>,
}

fn encoded(part: &str) -> String {
    utf8_percent_encode(part, COMPONENT).to_string()
}

fn query(pairs: &[(&str, &str)]) -> String {
    Serializer::new(String::new()).extend_pairs(pairs).finish()
}

fn limits(until: Option<Instant>) -> Limits {
    Limits {
        time: ANSWER,
        until,
        bytes: MOST_BYTES,
    }
}

fn unanswered(failure: Failure) -> Failure {
    match failure.is(TOO_LONG) {
        true => Failure::new("Pipedream response is too large."),
        false => rakazo_core::fetch::unreached(failure),
    }
}

fn cursor(page: &Value) -> Option<String> {
    page.get("page_info")
        .and_then(|page| owned(page, "end_cursor"))
}

impl Pipedream {
    pub fn new(http: HttpClient, settings: Settings, log: Logger) -> Self {
        Self {
            http,
            settings,
            log,
            token: Kept::new(Old::Waits),
            directory: Kept::new(Old::Waits),
        }
    }

    async fn token(&self) -> Result<Arc<String>, Failure> {
        let http = self.http.clone();
        let wanted = json!({
            "grant_type": "client_credentials",
            "client_id": self.settings.client,
            "client_secret": self.settings.secret,
            "scope": "connect:*",
        });
        let load = || async move {
            let asked = Asked {
                method: Method::POST,
                url: &format!("{ADDRESS}/v1/oauth/token"),
                headers: HeaderMap::new(),
                body: Some(wanted),
            };
            let answer = ask(&http, asked, limits(None)).await.map_err(unanswered)?;
            let body = String::from_utf8_lossy(&answer.body);
            let body: Value = match answer.status.is_success() && !body.is_empty() {
                true => parse_json(&body)?,
                false => Value::Null,
            };
            let Some(token) = owned(&body, "access_token") else {
                let status = answer.status.as_u16().to_string();
                let why = text(&body, "error").unwrap_or(&status);
                let message = format!("Pipedream authentication failed: {why}");
                return Err(Failure::new(message));
            };
            let lasts = body.get("expires_in").and_then(Value::as_f64);
            let lasts = (lasts.unwrap_or(3_600.0) - EARLY).clamp(0.0, 1e9);
            Ok((token, Duration::from_secs_f64(lasts)))
        };
        self.token.get(load).await
    }

    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        until: Option<Instant>,
    ) -> Result<Value, Failure> {
        let token = self.token().await?;
        let headers = [
            header("authorization", &format!("Bearer {token}"))?,
            header("x-pd-environment", self.settings.environment())?,
        ];
        let asked = Asked {
            method,
            url: &format!("{ADDRESS}{path}"),
            headers: headers.into_iter().collect(),
            body,
        };
        let answer = ask(&self.http, asked, limits(until)).await;
        let answer = answer.map_err(unanswered)?;
        let status = answer.status.as_u16();
        if status == 401 {
            self.token.forget();
        }
        let body = String::from_utf8_lossy(&answer.body);
        let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
        if !answer.status.is_success() {
            let message = format!("Pipedream returned HTTP {status}: {body}");
            let message = sanitize(&message, &[token.to_string()]);
            return Err(Failure::new(message).with_status(status));
        }
        match body {
            "" => Ok(json!({})),
            body => Ok(parse_json(body)?),
        }
    }

    fn project(&self) -> String {
        format!("/v1/connect/{}", encoded(&self.settings.project))
    }

    fn person(&self, context: &Context) -> Result<String, Failure> {
        actor_id(&self.settings.identity, context)
    }

    async fn listed(&self, context: &Context, app: Option<&str>) -> Result<Vec<Account>, Failure> {
        let (person, project) = (self.person(context)?, self.project());
        let page = async |after: Option<String>| {
            let mut pairs = vec![("external_user_id", person.as_str()), ("limit", "100")];
            pairs.extend(app.map(|app| ("app", app)));
            pairs.extend(after.as_deref().map(|after| ("after", after)));
            let path = format!("{project}/accounts?{}", query(&pairs));
            let page = self.ask(Method::GET, &path, None, context.until).await?;
            let accounts = list(&page, "data").iter().filter_map(|account| {
                let app = account.get("app").and_then(|app| owned(app, "name_slug"));
                Some(Account {
                    id: owned(account, "id")?,
                    works: account.get("healthy") != Some(&Value::Bool(false))
                        && account.get("dead") != Some(&Value::Bool(true)),
                    app,
                })
            });
            Ok::<_, Failure>((accounts.collect(), cursor(&page)))
        };
        pages(MOST_ACCOUNT_PAGES, page).await
    }

    async fn apps(self: &Arc<Self>) -> Result<Arc<Vec<App>>, Failure> {
        let own = self.clone();
        let load = || async move {
            let mut apps = Vec::new();
            let mut after: Option<String> = None;
            for _ in 0..MOST_APP_PAGES {
                let mut pairs = vec![("limit", "100"), ("has_actions", "true")];
                pairs.extend(after.as_deref().map(|after| ("after", after)));
                let path = format!("/v1/connect/apps?{}", query(&pairs));
                let page = own.ask(Method::GET, &path, None, None).await?;
                apps.extend(list(&page, "data").iter().filter_map(|app| {
                    let slug = owned(app, "name_slug")?;
                    Some(App {
                        name: owned(app, "name").unwrap_or_else(|| slug.clone()),
                        slug,
                        description: owned(app, "description"),
                        logo: owned(app, "img_src"),
                        connected: false,
                        no_auth: false,
                    })
                }));
                after = cursor(&page);
                if after.is_none() || apps.len() >= MOST_APPS {
                    break;
                }
            }
            Ok((apps, DIRECTORY))
        };
        self.directory.get(load).await
    }

    pub async fn warm(self: &Arc<Self>) -> Result<(), Failure> {
        self.apps().await.map(drop)
    }

    pub async fn catalog(
        self: &Arc<Self>,
        context: &Context,
        query: &str,
    ) -> Result<Vec<App>, Failure> {
        let (apps, accounts) = tokio::try_join!(self.apps(), self.listed(context, None))?;
        let accounts = accounts.iter().filter(|account| account.works);
        let connected: Vec<&str> = accounts.filter_map(|it| it.app.as_deref()).collect();
        let apps = apps.iter().map(|app| App {
            connected: connected.contains(&app.slug.as_str()),
            ..app.clone()
        });
        Ok(matching(apps, query))
    }

    /// The accounts of an organization that work. A person's are only known by their apps.
    pub async fn connected(&self, context: &Context) -> Result<Option<Vec<String>>, Failure> {
        if context.organization.is_none() {
            return Ok(None);
        }
        let accounts = self.listed(context, None).await?.into_iter();
        let working = accounts.filter(|account| account.works);
        Ok(Some(working.map(|account| account.id).collect()))
    }

    pub async fn tools(
        &self,
        context: &Context,
        app: &str,
        connections: &[Connection],
        network: &Network,
    ) -> Result<Vec<Tool>, Failure> {
        if !connections.iter().any(|connection| connection.app == app) {
            return Ok(Vec::new());
        }
        let token = self.token().await?;
        let secrets = [token.to_string()];
        let accounts = approved(connections, app);
        let mut asked = Vec::new();
        for (account, connection) in &accounts {
            let whose = Context {
                organization: connection.organization.clone(),
                ..context.clone()
            };
            asked.push(self.tools_of(whose, app, account, &token, network));
        }
        let answers = join_all(asked).await;
        if is_over(context.until) {
            return Err(late());
        }
        if let Some(Err(first)) = answers.first()
            && answers.iter().all(Result::is_err)
        {
            return Err(Failure::new(sanitize(&said(first), &secrets)));
        }
        let mut tools = Vec::new();
        for (answer, (_, connection)) in answers.into_iter().zip(accounts) {
            match answer {
                Ok(found) => tools.extend(found),
                Err(failure) => {
                    let failure = Failure::new(sanitize(&said(&failure), &secrets));
                    let fields = [
                        ("connector.app", app.into()),
                        ("connection.id", connection.id.as_str().into()),
                    ];
                    let message = "pipedream account discovery failed";
                    self.log.error(message, &failure, &fields);
                }
            }
        }
        Ok(tools)
    }

    async fn tools_of(
        &self,
        context: Context,
        app: &str,
        account: &str,
        token: &str,
        network: &Network,
    ) -> Result<Vec<Tool>, Failure> {
        let headers = [
            header("authorization", &format!("Bearer {token}"))?,
            header("x-pd-project-id", &self.settings.project)?,
            header("x-pd-environment", self.settings.environment())?,
            header("x-pd-external-user-id", &self.person(&context)?)?,
            header("x-pd-app-slug", app)?,
            header("x-pd-account-id", account)?,
        ];
        let until = Instant::now() + ANSWER;
        let until = context.until.map_or(until, |given| given.min(until));
        let url = inspect(TOOLS, network).await?;
        let headers = headers.into_iter().collect();
        let session = Session::of_source(url, headers, network.clone(), until).await?;
        let limits = ToolLimits::from_env(&|name| std::env::var(name).ok());
        let tools = session.tools_until(limits, until).await?.into_iter();
        let tools = tools.map(|tool| {
            let only_reads = match tool.destroys {
                true => Some(false),
                false => tool.only_reads,
            };
            let named = tool.description.or(tool.title);
            Tool {
                description: named.unwrap_or_else(|| tool.name.clone()),
                only_reads,
                is_batch: false,
                key: String::new(),
                name: tool.name,
            }
            .of_account(NAME, app)
        });
        Ok(tools.collect())
    }

    pub async fn begin(&self, context: &Context, app: &str, back: &str) -> Result<Begun, Failure> {
        let mut wanted = json!({
            "external_user_id": self.person(context)?,
            "success_redirect_uri": back,
            "error_redirect_uri": back,
            "scope": "connect:accounts:read connect:accounts:write",
        });
        let is_shared = context.organization.is_some();
        if let Some(wanted) = wanted.as_object_mut()
            && is_shared
        {
            wanted.insert("expires_in".into(), 600.into());
            wanted.insert("app_id".into(), app.into());
        }
        let path = format!("{}/tokens", self.project());
        let begun = self.ask(Method::POST, &path, Some(wanted), context.until);
        let begun = begun.await?;
        let mut url = secure(text(&begun, "connect_link_url"), "Pipedream")?;
        set_query(&mut url, "app", app);
        Ok(Begun {
            address: Some(url.into()),
            expires_at: owned(&begun, "expires_at").filter(|_| is_shared),
            ..Begun::now(app)
        })
    }

    pub async fn is_ready(&self, context: &Context, app: &str) -> Result<bool, Failure> {
        let accounts = self.listed(context, Some(app)).await?;
        let mut accounts = accounts.iter();
        Ok(accounts.any(|account| account.works && account.app.as_deref() == Some(app)))
    }

    /// The accounts of an app, whether they work or not.
    pub async fn accounts_of(&self, context: &Context, app: &str) -> Result<Vec<String>, Failure> {
        let wanted = app.to_lowercase();
        let accounts = self.listed(context, None).await?.into_iter();
        let is_of = |account: &Account| {
            let app = account.app.as_ref().map(|app| app.to_lowercase());
            app.as_ref() == Some(&wanted)
        };
        Ok(accounts.filter(is_of).map(|account| account.id).collect())
    }

    async fn delete(&self, accounts: Vec<Account>, until: Option<Instant>) -> Result<(), Failure> {
        let project = self.project();
        let mut deleted = Vec::new();
        for account in accounts {
            let path = format!("{project}/accounts/{}", encoded(&account.id));
            deleted.push(async move { self.ask(Method::DELETE, &path, None, until).await });
        }
        try_join_all(deleted).await.map(drop)
    }

    pub async fn revoke(&self, context: &Context, account: &str) -> Result<(), Unrevoked> {
        let listed = self.listed(context, None).await;
        let mut listed = listed.map_err(Unrevoked::untouched)?;
        listed.retain(|it| it.id == account || it.app.as_deref() == Some(account));
        let deleted = self.delete(listed, context.until).await;
        deleted.map_err(Unrevoked::begun)
    }

    pub async fn sweep(
        &self,
        context: &Context,
        app: &str,
        kept: &[String],
    ) -> Result<(), Failure> {
        let mut listed = self.listed(context, Some(app)).await?;
        listed.retain(|it| it.works && it.app.as_deref() == Some(app) && !kept.contains(&it.id));
        self.delete(listed, context.until).await
    }

    pub async fn account(
        &self,
        context: &Context,
        app: &str,
        current: Option<&str>,
        known: &[String],
    ) -> Result<Option<String>, Failure> {
        let is_new = |account: &String| !known.contains(account);
        if let Some(current) = current.filter(|current| *current != app) {
            return Ok(Some(current.to_owned()).filter(is_new));
        }
        let accounts = self.listed(context, Some(app)).await?.into_iter();
        let working = accounts.filter(|account| account.works);
        let mut new = working.map(|account| account.id).filter(is_new);
        Ok(new.next().filter(|_| new.next().is_none()))
    }

    pub(crate) async fn mailbox(
        &self,
        context: &Context,
        account: &str,
    ) -> Result<Option<String>, Failure> {
        let person = self.person(context)?;
        let pairs = [
            ("external_user_id", person.as_str()),
            ("account_id", account),
        ];
        let endpoint = URL_SAFE_NO_PAD.encode(MAILBOX);
        let path = format!("{}/proxy/{endpoint}?{}", self.project(), query(&pairs));
        match self.ask(Method::GET, &path, None, context.until).await {
            Ok(profile) => identity(200, profile.get("emailAddress")),
            Err(_) if is_over(context.until) => Err(late()),
            Err(failure) => match failure.status {
                Some(status) => identity(status, None),
                None => {
                    let secrets = [self.settings.secret.clone()];
                    Err(Failure::new(sanitize(&said(&failure), &secrets)))
                }
            },
        }
    }
}
