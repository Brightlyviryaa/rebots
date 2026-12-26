//! Apps connected through Composio. Mirrors
//! `packages/adapters/src/providers/integration/composio/composio-connector.ts`.

mod client;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;
use rakazo_core::js::text_of;
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use rakazo_core::upstream::HttpClient;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::client::{Client, part, rest};
use crate::accounts::Tool;
use crate::hidden::{shown, without_credentials};
use crate::http::{is_over, late};
use crate::kept::{Kept, Old};
use crate::provider::{Begun, Unrevoked, matching};
use crate::reading::{identity, is_true, key, list, owned, pages, text};
use crate::{App, Context, NO_SIGN_IN};

/// Whose session the list of all apps is read in.
const EVERYONE: &str = "__rakazo_catalog__";
const DIRECTORY: Duration = Duration::from_secs(60 * 60);
/// How long a sign-in that was begun may take to give its account.
const SIGN_IN: Duration = Duration::from_secs(20);
const SLOWEST_POLL: Duration = Duration::from_secs(5);
const MOST_PAGES: usize = 200;
const MOST_ACCOUNT_PAGES: usize = 20;
const MOST_SESSIONS: usize = 10_000;
/// States that people only leave by signing in again.
const ENDED: &str = "EXPIRED,INACTIVE,FAILED,REVOKED";
const ACTIVE: &str = "ACTIVE";
const RUNS_OTHERS: &str = "COMPOSIO_MULTI_EXECUTE_TOOL";
const MAILBOX: &str = "https://gmail.googleapis.com/gmail/v1/users/me/profile";

struct Listed {
    app: App,
    /// Nobody can sign in to it before this server has its own setup for it.
    needs_setup: bool,
}

/// An app as a session shows it.
struct Toolkit {
    slug: String,
    name: String,
    logo: Option<String>,
    no_auth: bool,
    account: Option<String>,
    is_active: bool,
}

impl Toolkit {
    fn read(item: &Value) -> Option<Self> {
        let account = item.get("connected_account");
        let account = account.filter(|account| !account.is_null());
        let status = account.and_then(|account| text(account, "status"));
        let no_auth = is_true(item, "is_no_auth");
        Some(Self {
            slug: owned(item, "slug")?,
            name: owned(item, "name").unwrap_or_default(),
            logo: item.get("meta").and_then(|meta| owned(meta, "logo")),
            no_auth,
            account: account.and_then(|account| owned(account, "id")),
            is_active: !no_auth && status == Some(ACTIVE),
        })
    }

    fn works(&self) -> bool {
        self.is_active || self.no_auth
    }
}

/// What Composio says of an app beside what sessions show.
struct Details {
    description: Option<String>,
    needs_setup: bool,
}

pub struct Composio {
    client: Client,
    log: Logger,
    directory: Kept<Vec<Listed>>,
    /// By whose they are.
    sessions: Mutex<IndexMap<String, String>>,
}

fn owner(context: &Context) -> String {
    match &context.organization {
        Some(organization) => format!("organization:{organization}"),
        None => context.user.clone(),
    }
}

fn items<'a>(answer: &'a Value, what: &str) -> Result<&'a [Value], Failure> {
    let items = answer.get("items").and_then(Value::as_array);
    let missing = || Failure::new(format!("Composio answered without {what}"));
    items.map(Vec::as_slice).ok_or_else(missing)
}

impl Composio {
    pub fn new(
        http: HttpClient,
        address: Option<&str>,
        key: &str,
        log: Logger,
    ) -> Result<Self, Failure> {
        Ok(Self {
            client: Client::new(http, address, key)?,
            log,
            directory: Kept::new(Old::Serves),
            sessions: Mutex::default(),
        })
    }

    /// The session in which someone's apps are seen: the last one, as long as Composio has it.
    async fn session(&self, owner: &str, until: Option<Instant>) -> Result<String, Failure> {
        let known = hold(&self.sessions).get(owner).cloned();
        if let Some(known) = known {
            let path = format!("/tool_router/session/{}", part(&known)?);
            let found = self.client.get(&path, &[], until).await;
            if let Some(id) = found.ok().and_then(|found| session_id(&found)) {
                return Ok(id);
            }
            hold(&self.sessions).swap_remove(owner);
        }
        let wanted = json!({
            "user_id": owner,
            "manage_connections": { "enable": false },
            "workbench": { "enable": false },
        });
        let made = self.client.post("/tool_router/session", wanted, until);
        let id = session_id(&made.await?);
        let id = id.ok_or_else(|| Failure::new("Composio answered without a session"))?;
        let mut sessions = hold(&self.sessions);
        if sessions.len() >= MOST_SESSIONS {
            sessions.shift_remove_index(0);
        }
        sessions.insert(owner.to_owned(), id.clone());
        Ok(id)
    }

    async fn toolkits(
        &self,
        session: &str,
        narrowed: &[(&str, &str)],
        cursor: Option<String>,
        until: Option<Instant>,
    ) -> Result<(Vec<Toolkit>, Option<String>), Failure> {
        let path = format!("/tool_router/session/{}/toolkits", part(session)?);
        let mut query = vec![("limit", "50")];
        if let Some(cursor) = &cursor {
            query.insert(0, ("cursor", cursor));
        }
        query.extend(narrowed);
        let page = self.client.get(&path, &query, until).await?;
        let toolkits = items(&page, "apps")?.iter().filter_map(Toolkit::read);
        Ok((toolkits.collect(), owned(&page, "next_cursor")))
    }

    async fn all_toolkits(
        &self,
        owner: &str,
        narrowed: &[(&str, &str)],
        most: usize,
        until: Option<Instant>,
    ) -> Result<Vec<Toolkit>, Failure> {
        let session = self.session(owner, until).await?;
        self.session_toolkits(&session, narrowed, most, until).await
    }

    async fn session_toolkits(
        &self,
        session: &str,
        narrowed: &[(&str, &str)],
        most: usize,
        until: Option<Instant>,
    ) -> Result<Vec<Toolkit>, Failure> {
        pages(most, |cursor| {
            self.toolkits(session, narrowed, cursor, until)
        })
        .await
    }

    /// What `list` answers page by page, each read as `read` does.
    async fn listed<T>(
        &self,
        list: &str,
        query: &[(&str, &str)],
        most: usize,
        until: Option<Instant>,
        read: impl Fn(&Value) -> Option<T>,
    ) -> Result<Vec<T>, Failure> {
        let page = async |cursor: Option<String>| {
            let mut query = query.to_vec();
            if let Some(cursor) = &cursor {
                query.push(("cursor", cursor));
            }
            let page = self.client.get(list, &query, until).await?;
            let read = items(&page, "a list")?.iter().filter_map(&read).collect();
            Ok::<(Vec<T>, _), Failure>((read, owned(&page, "next_cursor")))
        };
        pages(most, page).await
    }

    /// All apps, whoever asks.
    async fn directory(self: &Arc<Self>) -> Result<Arc<Vec<Listed>>, Failure> {
        let own = self.clone();
        let load = || async move {
            let listed = Box::pin(own.load()).await?;
            Ok((listed, DIRECTORY))
        };
        self.directory.get(load).await
    }

    pub async fn warm(self: &Arc<Self>) -> Result<(), Failure> {
        self.directory().await.map(drop)
    }

    async fn load(&self) -> Result<Vec<Listed>, Failure> {
        // A key that is refused is told once, by this.
        let session = self.session(EVERYONE, None).await?;
        let toolkits = self.session_toolkits(&session, &[], MOST_PAGES, None);
        let details = async { self.details().await.map_err(|failure| shown(&failure)) };
        // Without them every app is listed.
        let label = "load composio toolkit metadata";
        let details = self.log.best_effort(label, details);
        let (toolkits, details) = tokio::join!(toolkits, details);
        let details = details.unwrap_or_default();
        let listed = toolkits?.into_iter().map(|toolkit| {
            let slug = key(&toolkit.slug);
            let details = details.get(&slug);
            // Its sign-in only takes business accounts.
            let name = match slug.as_str() {
                "whatsapp" => "WhatsApp Business".into(),
                _ => toolkit.name,
            };
            Listed {
                app: App {
                    slug: toolkit.slug,
                    name,
                    description: details.and_then(|details| details.description.clone()),
                    logo: toolkit.logo,
                    connected: false,
                    no_auth: toolkit.no_auth,
                },
                needs_setup: !toolkit.no_auth && details.is_some_and(|it| it.needs_setup),
            }
        });
        Ok(listed.collect())
    }

    /// Composio has no sign-in of its own for some apps. They are hidden until this server's
    /// project has one.
    async fn details(&self) -> Result<HashMap<String, Details>, Failure> {
        let most = [("limit", "1000")];
        let toolkits = self.listed("/toolkits", &most, MOST_PAGES, None, |item| {
            let slug = key(text(item, "slug")?);
            let schemes = item.get("composio_managed_auth_schemes");
            let has_none = schemes.and_then(Value::as_array).is_some_and(Vec::is_empty);
            let description = item.get("meta").and_then(|meta| owned(meta, "description"));
            Some((slug, description, has_none && !is_true(item, "no_auth")))
        });
        let configured = async {
            let most = [("limit", "100")];
            let read = |item: &Value| {
                let is_enabled = text(item, "status") == Some("ENABLED");
                let slug = item.get("toolkit").and_then(|app| text(app, "slug"));
                slug.filter(|_| is_enabled).map(key)
            };
            let configured = self.listed("/auth_configs", &most, MOST_PAGES, None, read);
            configured.await.map_err(|failure| shown(&failure))
        };
        let label = "load composio sign-in setup";
        let configured = self.log.best_effort(label, configured);
        let (toolkits, configured) = tokio::join!(toolkits, configured);
        let configured = configured.map(HashSet::<String>::from_iter);
        let details = toolkits?.into_iter().map(|(slug, description, has_none)| {
            let lacks = configured.as_ref().is_some_and(|it| !it.contains(&slug));
            let details = Details {
                description,
                needs_setup: has_none && lacks,
            };
            (slug, details)
        });
        Ok(details.collect())
    }

    pub async fn catalog(
        self: &Arc<Self>,
        context: &Context,
        query: &str,
    ) -> Result<Vec<App>, Failure> {
        let owner = owner(context);
        let own = [("is_connected", "true")];
        let own = self.all_toolkits(&owner, &own, MOST_PAGES, context.until);
        let (directory, own) = tokio::try_join!(self.directory(), own)?;
        // An app whose account ended stays, to be signed in to again or removed.
        let own: HashMap<String, bool> = own.iter().fold(HashMap::new(), |mut own, toolkit| {
            *own.entry(key(&toolkit.slug)).or_default() |= toolkit.works();
            own
        });
        let apps = directory.iter().filter_map(|listed| {
            let account = own.get(&key(&listed.app.slug));
            if listed.needs_setup && account.is_none() {
                return None;
            }
            let mut app = listed.app.clone();
            app.connected = account.is_some_and(|works| *works);
            Some(app)
        });
        Ok(matching(apps, query))
    }

    async fn accounts(
        &self,
        owner: &str,
        app: Option<&str>,
        statuses: &str,
        until: Option<Instant>,
    ) -> Result<Vec<String>, Failure> {
        let mut query = vec![("statuses", statuses)];
        query.extend(app.map(|app| ("toolkit_slugs", app)));
        query.push(("user_ids", owner));
        let id = |item: &Value| owned(item, "id");
        let list = "/connected_accounts";
        self.listed(list, &query, MOST_ACCOUNT_PAGES, until, id)
            .await
    }

    /// The accounts that work.
    pub async fn connected(&self, context: &Context) -> Result<Vec<String>, Failure> {
        self.accounts(&owner(context), None, ACTIVE, context.until)
            .await
    }

    /// The accounts that need a new sign-in.
    pub async fn ended(&self, context: &Context) -> Result<Vec<String>, Failure> {
        self.accounts(&owner(context), None, ENDED, context.until)
            .await
    }

    /// The actions of an app.
    pub async fn tools(
        self: &Arc<Self>,
        context: &Context,
        app: &str,
    ) -> Result<Vec<Tool>, Failure> {
        let wanted = key(app);
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let directory = self.directory().await.unwrap_or_default();
        let known = directory.iter().map(|listed| &listed.app.slug);
        // The last of them, where several differ only in their letters.
        let known = known.rev().find(|slug| key(slug) == wanted).cloned();
        let slug = known.unwrap_or_else(|| rakazo_core::js::trim(app).to_uppercase());
        let mut tools = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            if is_over(context.until) {
                return Err(late());
            }
            let is_endless = cursor
                .as_ref()
                .is_some_and(|cursor| !seen.insert(cursor.clone()));
            if is_endless || seen.len() > MOST_PAGES {
                let message = "App tool catalog pagination did not terminate";
                return Err(Failure::new(message));
            }
            let mut query = vec![("toolkit_slug", slug.as_str()), ("limit", "200")];
            query.extend(cursor.iter().map(|cursor| ("cursor", cursor.as_str())));
            let page = self.client.get("/tools", &query, context.until).await?;
            tools.extend(items(&page, "tools")?.iter().filter_map(tool));
            cursor = owned(&page, "next_cursor");
            if cursor.is_none() {
                return Ok(tools);
            }
        }
    }

    pub async fn begin(&self, context: &Context, app: &str, back: &str) -> Result<Begun, Failure> {
        let session = self.session(&owner(context), context.until).await?;
        let path = format!("/tool_router/session/{}/link", part(&session)?);
        let wanted = json!({ "toolkit": app, "callback_url": back });
        let linked = self.client.post(&path, wanted, context.until).await;
        let linked = match linked.map_err(Failure::from) {
            Ok(linked) => linked,
            Err(failure) if needs_no_account(&failure.message) => return Ok(Begun::now(app)),
            Err(failure) if failure.message.contains("ToolRouterV2_NoManagedAuth") => {
                let message = "This app needs its own sign-in setup to connect.";
                let cause = Failure::new(without_credentials(&failure.message));
                return Err(Failure::named(NO_SIGN_IN, message).caused_by(cause));
            }
            Err(failure) => return Err(shown(&failure)),
        };
        let request = owned(&linked, "connected_account_id");
        let Some(url) = owned(&linked, "redirect_url") else {
            let account = match &request {
                Some(request) => self.signed_in(request, context.until).await.ok(),
                None => None,
            };
            let account = account.or(request);
            return Ok(Begun {
                needs_completion: key(app) == "gmail"
                    || (context.organization.is_some() && account.is_some()),
                ..Begun::now(account.as_deref().unwrap_or(app))
            });
        };
        let missing = "Authorization has no connection request ID.";
        Ok(Begun {
            address: Some(url),
            state: request.ok_or_else(|| Failure::new(missing))?,
            needs_completion: false,
            expires_at: None,
        })
    }

    /// Waits until a sign-in has its account, and says which.
    async fn signed_in(&self, request: &str, until: Option<Instant>) -> Result<String, Failure> {
        let path = format!("/connected_accounts/{}", part(request)?);
        let end = Instant::now() + SIGN_IN;
        let mut wait = Duration::from_secs(1);
        loop {
            let (after, is_limited) = match self.client.get(&path, &[], until).await {
                Ok(account) => match text(&account, "status") {
                    Some(ACTIVE) => {
                        let missing = || Failure::new("Composio answered without an account");
                        return owned(&account, "id").ok_or_else(missing);
                    }
                    Some(status @ ("FAILED" | "EXPIRED" | "REVOKED")) => {
                        let message = format!("Connection request failed with status: {status}");
                        return Err(Failure::new(message));
                    }
                    _ => (wait, false),
                },
                Err(refusal) if refusal.failure.status == Some(429) => {
                    let asked = refusal.wait.unwrap_or_default().clamp(0.0, 60_000.0);
                    (wait.max(Duration::from_secs_f64(asked / 1_000.0)), true)
                }
                Err(refusal) => return Err(refusal.failure),
            };
            let left = end.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                rest(after.min(left), until).await?;
            }
            if left.is_zero() || (is_limited && end <= Instant::now()) {
                let message = format!("Connection request timed out for {request}");
                return Err(Failure::named(LATE, message));
            }
            wait = wait.mul_f64(1.5).min(SLOWEST_POLL);
        }
    }

    /// Whether someone is signed in to an app, or needs no account for it.
    pub async fn is_ready(&self, context: &Context, app: &str) -> Result<bool, Failure> {
        let session = self.session(&owner(context), context.until).await?;
        let narrowed = [("search", app)];
        let found = self.toolkits(&session, &narrowed, None, context.until);
        let (toolkits, _) = found.await?;
        let wanted = key(app);
        let found = toolkits.iter().find(|toolkit| key(&toolkit.slug) == wanted);
        Ok(found.is_some_and(Toolkit::works))
    }

    /// The accounts of an app that work. An app that only shows one in the session has that one.
    async fn accounts_of(
        &self,
        owner: &str,
        app: &str,
        until: Option<Instant>,
    ) -> Result<Vec<String>, Failure> {
        let listed = self.accounts(owner, Some(app), ACTIVE, until).await;
        if let Ok(listed) = listed
            && !listed.is_empty()
        {
            return Ok(listed);
        }
        if is_over(until) {
            return Err(late());
        }
        let own = [("is_connected", "true")];
        let own = self.all_toolkits(owner, &own, MOST_ACCOUNT_PAGES, until);
        let wanted = key(app);
        let mut own = own.await?.into_iter();
        let found = own.find(|toolkit| toolkit.is_active && key(&toolkit.slug) == wanted);
        Ok(found.and_then(|found| found.account).into_iter().collect())
    }

    /// Ends an account. What is known of it may be its id, a sign-in's or only the app's slug.
    pub async fn revoke(&self, context: &Context, account: &str) -> Result<(), Unrevoked> {
        let of = owner(context);
        let listed = self.accounts_of(&of, account, context.until).await;
        let listed = listed.map_err(Unrevoked::untouched)?;
        let found = match listed.into_iter().next() {
            Some(found) => Some(found),
            None => self.signed_in(account, context.until).await.ok(),
        };
        let id = found.as_deref().unwrap_or(account);
        self.remove(id, context.until)
            .await
            .map_err(Unrevoked::begun)
    }

    async fn remove(&self, account: &str, until: Option<Instant>) -> Result<(), Failure> {
        let path = format!("/connected_accounts/{}", part(account)?);
        match self.client.delete(&path, until).await {
            Err(refusal) if refusal.failure.status != Some(404) => Err(refusal.failure),
            _ => Ok(()),
        }
    }

    /// Ends a sign-in that nobody finished, so that its page cannot make an account any more.
    pub async fn cancel(&self, context: &Context, request: &str) -> Result<(), Failure> {
        match rakazo_core::js::trim(request) {
            "" => Ok(()),
            request => self.remove(request, context.until).await,
        }
    }

    /// Which account a sign-in made, unless it is one of those that are known.
    pub async fn account(
        &self,
        context: &Context,
        app: &str,
        current: Option<&str>,
        known: &[String],
    ) -> Result<Option<String>, Failure> {
        let is_new = |account: &String| !known.contains(account);
        if let Some(current) = current
            && key(current) != key(app)
        {
            // Never another account where this one is not found: it would be somebody else's.
            let found = self.signed_in(current, context.until).await;
            return Ok(found.ok().filter(is_new));
        }
        let of = owner(context);
        let accounts = self.accounts_of(&of, app, context.until).await?;
        let mut new = accounts.into_iter().filter(is_new);
        Ok(new.next().filter(|_| new.next().is_none()))
    }

    /// The accounts whose mailbox can be asked for.
    pub(crate) async fn mailboxes(
        &self,
        context: &Context,
        app: &str,
    ) -> Result<HashSet<String>, Failure> {
        let of = owner(context);
        let accounts = self.accounts(&of, Some(app), ACTIVE, context.until);
        match accounts.await {
            Ok(accounts) => Ok(accounts.into_iter().collect()),
            Err(_) if is_over(context.until) => Err(late()),
            Err(failure) => Err(shown(&failure)),
        }
    }

    /// Whose mailbox an account is.
    pub(crate) async fn mailbox(
        &self,
        context: &Context,
        account: &str,
    ) -> Result<Option<String>, Failure> {
        let wanted = json!({
            "endpoint": MAILBOX,
            "method": "GET",
            "connected_account_id": account,
            "parameters": [],
        });
        let path = "/tools/execute/proxy";
        let profile = self.client.post(path, wanted, context.until).await;
        let failure = match profile {
            Ok(profile) => {
                let status = profile.get("status").and_then(Value::as_u64);
                let status = status.and_then(|status| u16::try_from(status).ok());
                let address = profile.pointer("/data/emailAddress");
                return identity(status.unwrap_or_default(), address);
            }
            Err(refusal) => refusal.failure,
        };
        if is_over(context.until) {
            return Err(late());
        }
        let is_gone = failure.code.as_deref() == Some("ToolRouterV2_InvalidConnectedAccountIds");
        match failure.status {
            Some(400) if is_gone => Ok(None),
            Some(status) => identity(status, None),
            None => Err(shown(&failure)),
        }
    }
}

/// The id of a session that says how it is set up.
fn session_id(session: &Value) -> Option<String> {
    session.get("config").filter(|config| config.is_object())?;
    owned(session, "session_id")
}

fn needs_no_account(message: &str) -> bool {
    message.contains("ToolkitsIsNoAuth") || message.contains("does not require authentication")
}

fn tool(item: &Value) -> Option<Tool> {
    if !item.is_object() && !item.is_array() {
        return None;
    }
    let given = |of: &Value, name: &str| {
        let given = of.get(name).filter(|given| !given.is_null());
        given.map(text_of)
    };
    let function = item.get("function");
    let function = function.filter(|it| it.is_object() || it.is_array());
    let function = function.filter(|_| text(item, "type") == Some("function"));
    let (name, description, only_reads) = match function {
        Some(function) => (
            given(function, "name")?,
            given(function, "description"),
            None,
        ),
        None => {
            let name = given(item, "slug").or_else(|| given(item, "name"))?;
            let tags = list(item, "tags");
            let has = |name: &str| tags.iter().any(|tag| tag == name);
            let changes = ["destructiveHint", "createHint", "updateHint"];
            let only_reads = has("readOnlyHint") && !changes.iter().any(|name| has(name));
            (name, given(item, "description"), only_reads.then_some(true))
        }
    };
    if name.is_empty() {
        return None;
    }
    Some(Tool {
        description: description.unwrap_or_else(|| name.clone()),
        only_reads,
        is_batch: name == RUNS_OTHERS,
        key: name.clone(),
        name,
    })
}
