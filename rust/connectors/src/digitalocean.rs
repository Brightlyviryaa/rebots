//! Apps connected through DigitalOcean's Action Gateway. Mirrors
//! `packages/adapters/src/providers/integration/digitalocean/digitalocean-connector.ts`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::try_join_all;
use http::Method;
use indexmap::IndexMap;
use percent_encoding::utf8_percent_encode;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{TOO_LONG, unreached};
use rakazo_core::js::{COMPONENT, parse_json, prefix};
use rakazo_core::locks::hold;
use rakazo_core::upstream::HttpClient;
use rakazo_mcp::failure::sanitize;
use serde_json::{Value, json};
use tokio::time::Instant;
use url::form_urlencoded::Serializer;

use crate::accounts::{Tool, actor_id};
use crate::http::{Asked, Limits, ask, header};
use crate::kept::{Kept, Old};
use crate::provider::{Begun, Unrevoked, matching};
use crate::reading::{is_true, list, owned, secure, text};
use crate::{App, Context};

const ADDRESS: &str = "https://api.digitalocean.com/v2/action-gateway";
const DIRECTORY: Duration = Duration::from_secs(10 * 60);
const ANSWER: Duration = Duration::from_secs(30);
const PAGE: usize = 100;
const MOST_PAGES: usize = 20;
const MOST_BYTES: usize = 2 * 1024 * 1024;
/// How many apps the tools of are kept.
const MOST_KEPT: usize = 256;

struct Account {
    id: String,
    app: String,
    works: bool,
}

type Tools = (Arc<Vec<Tool>>, Instant);

pub struct DigitalOcean {
    http: HttpClient,
    token: String,
    /// By which people are told apart without naming them.
    identity: String,
    directory: Kept<Vec<App>>,
    tools: Mutex<IndexMap<String, Tools>>,
}

/// What a refusal says, or else the start of its text.
fn told(body: &str) -> String {
    let parsed = parse_json::<Value>(body).unwrap_or_default();
    let message = parsed.get("message").filter(|message| !message.is_null());
    let message = message.or_else(|| parsed.pointer("/error/message"));
    let message = message.and_then(Value::as_str);
    message.unwrap_or_else(|| prefix(body, 500)).to_owned()
}

impl DigitalOcean {
    pub fn new(http: HttpClient, token: String, identity: String) -> Self {
        Self {
            http,
            token,
            identity,
            directory: Kept::new(Old::Waits),
            tools: Mutex::default(),
        }
    }

    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        until: Option<Instant>,
    ) -> Result<Value, Failure> {
        let token = header("authorization", &format!("Bearer {}", self.token))?;
        let asked = Asked {
            method,
            url: &format!("{ADDRESS}{path}"),
            headers: [token].into_iter().collect(),
            body,
        };
        let limits = Limits {
            time: ANSWER,
            until,
            bytes: MOST_BYTES,
        };
        let answer = ask(&self.http, asked, limits).await;
        let answer = answer.map_err(|failure| match failure.is(TOO_LONG) {
            true => Failure::new("DigitalOcean response is too large."),
            false => unreached(failure),
        })?;
        let body = String::from_utf8_lossy(&answer.body);
        let body = body.strip_prefix('\u{feff}').unwrap_or(&body);
        if !answer.status.is_success() {
            let status = answer.status.as_u16();
            let message = format!("DigitalOcean returned HTTP {status}: {}", told(body));
            let message = sanitize(&message, std::slice::from_ref(&self.token));
            return Err(Failure::new(message).with_status(status));
        }
        match body {
            "" => Ok(json!({})),
            body => Ok(parse_json(body)?),
        }
    }

    /// The items of all pages of a list.
    async fn listed(
        &self,
        path: &str,
        name: &str,
        narrowed: &[(&str, &str)],
        until: Option<Instant>,
    ) -> Result<Vec<Value>, Failure> {
        let mut all = Vec::new();
        for page in 1..=MOST_PAGES {
            let query = Serializer::new(String::new())
                .extend_pairs(narrowed)
                .append_pair("page", &page.to_string())
                .append_pair("per_page", &PAGE.to_string())
                .finish();
            let path = format!("{path}?{query}");
            let answer = self.ask(Method::GET, &path, None, until).await?;
            let items = list(&answer, name);
            all.extend_from_slice(items);
            let total = answer.pointer("/pagination/total").and_then(Value::as_f64);
            if items.len() < PAGE || (page * PAGE) as f64 >= total.unwrap_or_default() {
                break;
            }
        }
        Ok(all)
    }

    fn person(&self, context: &Context) -> Result<String, Failure> {
        let mut id = actor_id(&self.identity, context)?;
        id.truncate(64);
        Ok(id)
    }

    async fn accounts(
        &self,
        context: &Context,
        app: Option<&str>,
    ) -> Result<Vec<Account>, Failure> {
        let person = self.person(context)?;
        let mut narrowed = vec![("user_id", person.as_str())];
        narrowed.extend(app.map(|app| ("provider", app)));
        let listed = self.listed("/connections", "connections", &narrowed, context.until);
        let listed = listed.await?;
        // The list also holds those whose person's id only contains this one.
        let own = listed
            .iter()
            .filter(|it| text(it, "user_id") == Some(&person));
        let read = own.filter_map(|account| {
            Some(Account {
                id: owned(account, "id")?,
                app: owned(account, "provider")?,
                works: text(account, "status") == Some("active"),
            })
        });
        Ok(read.collect())
    }

    async fn working(&self, context: &Context, app: Option<&str>) -> Result<Vec<Account>, Failure> {
        let mut accounts = self.accounts(context, app).await?;
        accounts.retain(|account| account.works);
        Ok(accounts)
    }

    /// The sign-ins that the team registered itself, by app. They go before DigitalOcean's.
    async fn own_sign_ins(
        &self,
        until: Option<Instant>,
    ) -> Result<HashMap<String, String>, Failure> {
        let path = "/provider-credentials";
        let answer = self.ask(Method::GET, path, None, until).await?;
        let mut own = HashMap::new();
        for credential in list(&answer, "credentials") {
            let is_usable = text(credential, "kind")
                == Some("PROVIDER_CREDENTIAL_KIND_OAUTH_CLIENT")
                && text(credential, "status") == Some("PROVIDER_CREDENTIAL_STATUS_ACTIVE");
            let app = owned(credential, "provider");
            if let (true, Some(app), Some(id)) = (is_usable, app, owned(credential, "id")) {
                own.entry(app).or_insert(id);
            }
        }
        Ok(own)
    }

    /// The apps that take one sign-in and no other setting.
    async fn apps(self: &Arc<Self>) -> Result<Arc<Vec<App>>, Failure> {
        let own = self.clone();
        let load = || async move {
            let until = Some(Instant::now() + ANSWER);
            let listed = own.ask(Method::GET, "/tools/providers", None, until);
            let (listed, own) = tokio::try_join!(listed, own.own_sign_ins(until))?;
            let apps = list(&listed, "providers").iter().filter_map(|app| {
                let slug = owned(app, "name")?;
                let mut settings = list(app, "connection_parameters").iter();
                let ways = list(app, "auth_types");
                let has = |way: &str| ways.iter().any(|known| known == way);
                let is_usable = !settings.any(|setting| is_true(setting, "required"))
                    && (has("oauth") || (has("user_oauth_app") && own.contains_key(&slug)));
                is_usable.then(|| App {
                    name: owned(app, "display_name").unwrap_or_else(|| slug.clone()),
                    slug,
                    description: owned(app, "description"),
                    logo: None,
                    connected: false,
                    no_auth: false,
                })
            });
            Ok((apps.collect(), DIRECTORY))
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
        let (apps, accounts) = tokio::try_join!(self.apps(), self.working(context, None))?;
        let apps = apps.iter().map(|app| App {
            connected: accounts.iter().any(|account| account.app == app.slug),
            ..app.clone()
        });
        Ok(matching(apps, query))
    }

    pub async fn connected(&self, context: &Context) -> Result<Vec<String>, Failure> {
        let accounts = self.working(context, None).await?.into_iter();
        Ok(accounts.map(|account| account.id).collect())
    }

    pub async fn is_ready(&self, context: &Context, app: &str) -> Result<bool, Failure> {
        let accounts = self.working(context, Some(app)).await?;
        Ok(!accounts.is_empty())
    }

    pub async fn tools(&self, context: &Context, app: &str) -> Result<Vec<Tool>, Failure> {
        let known = hold(&self.tools).get(app).cloned();
        if let Some((tools, until)) = known
            && until > Instant::now()
        {
            return Ok(tools.to_vec());
        }
        let narrowed = [("toolkit_id", app)];
        let listed = self.listed("/tools", "tools", &narrowed, context.until);
        let listed = listed.await?;
        let tools = listed.iter().filter_map(|tool| {
            let name = match owned(tool, "toolSlug") {
                Some(slug) => slug,
                None => format!("{app}_{}", text(tool, "name")?),
            };
            let description = owned(tool, "description").or_else(|| owned(tool, "title"));
            let only_reads = tool.pointer("/annotations/readOnlyHint");
            Some(Tool {
                description: description.unwrap_or_else(|| name.clone()),
                only_reads: only_reads.and_then(Value::as_bool),
                is_batch: false,
                key: name.clone(),
                name,
            })
        });
        let tools: Arc<Vec<Tool>> = Arc::new(tools.collect());
        let mut kept = hold(&self.tools);
        if !kept.contains_key(app) && kept.len() >= MOST_KEPT {
            kept.shift_remove_index(0);
        }
        let until = Instant::now() + DIRECTORY;
        kept.insert(app.to_owned(), (tools.clone(), until));
        Ok(tools.to_vec())
    }

    pub async fn begin(&self, context: &Context, app: &str) -> Result<Begun, Failure> {
        let own = self.own_sign_ins(context.until).await?;
        let mut wanted = json!({ "provider": app, "user_id": self.person(context)? });
        if let (Some(wanted), Some(own)) = (wanted.as_object_mut(), own.get(app)) {
            let own = json!({ "team_credential": { "credential_id": own } });
            wanted.insert("credential".into(), own);
        }
        let begun = self.ask(Method::POST, "/connections", Some(wanted), context.until);
        let begun = begun.await?;
        let account = begun.get("connection").and_then(|it| owned(it, "id"));
        let account = account.ok_or_else(|| Failure::new("DigitalOcean named no connection"))?;
        let sign_in = begun.get("authorization").unwrap_or(&Value::Null);
        let address = match text(sign_in, "connect_url") {
            Some(address) => Some(secure(Some(address), "DigitalOcean")?.into()),
            None => None,
        };
        Ok(Begun {
            address,
            expires_at: owned(sign_in, "expires_at"),
            ..Begun::now(&account)
        })
    }

    async fn delete(&self, accounts: Vec<Account>, until: Option<Instant>) -> Result<(), Failure> {
        let mut deleted = Vec::new();
        for account in accounts {
            let id = utf8_percent_encode(&account.id, COMPONENT);
            let path = format!("/connections/{id}");
            deleted.push(async move {
                match self.ask(Method::DELETE, &path, None, until).await {
                    Err(failure) if failure.status != Some(404) => Err(failure),
                    _ => Ok(()),
                }
            });
        }
        try_join_all(deleted).await.map(drop)
    }

    pub async fn revoke(&self, context: &Context, account: &str) -> Result<(), Unrevoked> {
        let listed = self.accounts(context, None).await;
        let mut listed = listed.map_err(Unrevoked::untouched)?;
        listed.retain(|it| it.id == account || it.app == account);
        let deleted = self.delete(listed, context.until).await;
        deleted.map_err(Unrevoked::begun)
    }

    pub async fn sweep(
        &self,
        context: &Context,
        app: &str,
        kept: &[String],
    ) -> Result<(), Failure> {
        let mut listed = self.working(context, Some(app)).await?;
        listed.retain(|account| !kept.contains(&account.id));
        self.delete(listed, context.until).await
    }

    /// Everyone has one account for each app, so an app's slug means the one that is new.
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
        let accounts = self.working(context, Some(app)).await?.into_iter();
        let mut new = accounts.map(|account| account.id).filter(is_new);
        Ok(new.next().filter(|_| new.next().is_none()))
    }
}
