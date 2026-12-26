//! Procedures: finding one, checking what it is given and answers, and telling clients what went
//! wrong. Mirrors `apps/api/src/http/rpc-route.ts`, `rpc-errors.ts` and the shared middleware of
//! `router.ts`.

mod after;
pub mod error;
pub mod labs;

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;

use rakazo_contract::rpc::{Refusal, decode_body, encode, public_issues};
use rakazo_contract::value::Value;
use rakazo_contract::{Contract, Procedure};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::logging::Logger;
use rakazo_core::sealed::Sealer;
use rakazo_core::upstream::HttpClient;
use rakazo_db::Database;
use rakazo_db::outage::Outage;
use rakazo_db::query::Scoped;

use crate::artifacts::Markups;
use crate::auth::audit::{self, Caller, Change, procedure_event};
use crate::auth::session::{Actor, Member};
use crate::config::Site;
use crate::favicons::Favicons;
use crate::integrations::connections::Apps;
use crate::integrations::plugins::marketplace::Marketplace;
use crate::integrations::sources::device_flow::DeviceFlows;
use crate::messaging::Messaging;
use crate::models::outside::Outside;
use crate::pages::lists::PageLists;
use crate::push::portraits::Portraits;
use crate::realtime::Signals;
use crate::releases::Releases;
use crate::routes;
use crate::storage::Files;
use crate::stored::Warned;
use crate::vault::logins::Logins;
use error::{Error, Refused};
use labs::Deployment;

/// What a paused Space's members can still do: find their other Spaces and hear of changes.
const WHILE_PAUSED: [&str; 5] = [
    "spaces/list",
    "organizations/list",
    "notifications/subscribe",
    "notifications/subscribeCalls",
    "notifications/declineIncomingCall",
];

/// What handlers share.
pub struct Services {
    pub contract: Contract,
    pub warned: Warned,
    pub labs: Deployment,
    pub db: Database,
    pub outage: Arc<Outage>,
    pub log: Logger,
    pub signals: Signals,
    pub site: Site,
    pub files: Files,
    /// Encrypts the credentials members store.
    pub sealer: Arc<Sealer>,
    pub page_lists: PageLists,
    /// How bots look in notifications.
    pub portraits: Portraits,
    pub markups: Markups,
    pub favicons: Favicons,
    /// Asks other services.
    pub client: HttpClient,
    pub releases: Releases,
    /// Asks model providers for members.
    pub outside: Outside,
    /// Sign-ins to apps that members finish on another device.
    pub device_flows: DeviceFlows,
    pub marketplace: Marketplace,
    /// The providers through which members connect apps.
    pub apps: Apps,
    /// The password managers whose logins members may use.
    pub logins: Logins,
    /// The chat apps in which people write to their bots.
    pub messaging: Messaging,
}

/// One procedure call of a signed-in member. Work that goes on after its answer takes a copy.
#[derive(Clone)]
pub struct Call {
    pub services: Arc<Services>,
    pub actor: Actor,
    /// The sign-in the request presents.
    pub session_id: String,
    pub caller: Caller,
    /// The rows this member may see.
    pub db: Scoped,
}

impl Call {
    pub fn of(services: &Arc<Services>, member: Member, caller: &Caller) -> Self {
        let Member {
            actor, session_id, ..
        } = member;
        Self {
            services: services.clone(),
            db: services.db.tenant(&actor.space_id, &actor.user_id),
            actor,
            session_id,
            caller: caller.clone(),
        }
    }

    /// Records a change that is already made in the audit log of the organization it is about.
    pub async fn record(&self, change: Change<'_>) {
        let Services { db, log, .. } = &*self.services;
        let user_id = &self.actor.user_id;
        change.record(db, log, user_id, &self.caller).await;
    }
}

pub type Handled = Pin<Box<dyn Future<Output = Result<Value, Error>> + Send>>;
pub type Handler = fn(Call, Value) -> Handled;

/// Names handlers by the procedure they answer.
macro_rules! procedures {
    ($($path:literal => $handler:path),* $(,)?) => {
        [$(($path, (|call, input| Box::pin($handler(call, input))) as $crate::rpc::Handler)),*]
    };
}
pub(crate) use procedures;

/// Procedures that depend on or change what an organization pays, which the TypeScript API still does.
const BILLED: [&str; 6] = [
    "apiKeys/create",
    "feedback/submit",
    "onboarding/checklist",
    "onboarding/signupSurvey",
    "organizations/invitations/accept",
    "organizations/members/remove",
];
/// Parts of the contract the TypeScript API still answers wherever organizations pay.
const BILLED_PARTS: [&str; 3] = ["accessGrants/", "billing/", "cloudComputers/"];
/// Events for a product analytics provider, which the TypeScript API still sends.
const TRACKED: [&str; 22] = [
    "analytics/",
    "bots/archive",
    "bots/create",
    "bots/duplicate",
    "bots/importCreate",
    "bots/importMany",
    "bots/update",
    "connections/begin",
    "connections/catalog",
    "connections/complete",
    "connections/reconnectOrganization",
    "connections/revoke",
    "externalConversations/answer",
    "models/disconnect",
    "onboarding/choose",
    "onboarding/dismissFocus",
    "routines/create",
    "routines/remove",
    "routines/update",
    "threads/answer",
    "threads/followUp",
    "threads/send",
];
/// Procedures that send email where a provider is configured, which the TypeScript API still does.
const EMAILED: [&str; 4] = [
    "marketplace/review",
    "organizations/invitations/create",
    "organizations/invitations/createMany",
    "spaces/invites/create",
];
/// Sends email as a bot where bots can, which the TypeScript API still does.
const SENT_BY_BOT: &str = "mail/send";
/// Procedures that also reach Apple's notification service, which the TypeScript API still does.
const PUSHED: [&str; 4] = [
    "notifications/followWorkActivity",
    "notifications/registerDesktopPush",
    "notifications/registerWorkActivityStarts",
    "notifications/unregisterPush",
];
/// Says or changes what a bot does in meetings, or ends those of someone who leaves. The TypeScript
/// API still does that where they are on.
const MEETING: [&str; 6] = [
    "bots/archive",
    "bots/get",
    "bots/setAccess",
    "organizations/members/remove",
    "spaces/members/leave",
    "spaces/members/remove",
];
/// Signs in to a site in a protected browser, which only the TypeScript API can open.
const PROTECTED: &str = "organizations/vault/signIn";
/// Procedures that answer what this server offers the person. The TypeScript API still knows it
/// where members pay, or where a provider of meetings or of purchases is on.
const OFFERS: [&str; 4] = [
    "bootstrap",
    "me",
    "preferences/adoptTimezone",
    "preferences/update",
];
/// Parts of the contract about which model runs for whom, which the TypeScript API still knows
/// where members pay for models.
const SOLD: [&str; 12] = [
    "autoReview/",
    "bots/create",
    "bots/importCreate",
    "bots/importMany",
    "bots/importPreview",
    "bots/update",
    "models/",
    "routines/create",
    "routines/update",
    "spacePolicy/save",
    "threads/react",
    "threads/send",
];
/// Of those, what is the same wherever members pay.
const NOT_SOLD: [&str; 4] = [
    "models/backups",
    "models/credentials",
    "models/disconnectPreview",
    "models/rename",
];

/// Procedures that read or store a secret where another store than the database keeps them, which
/// the TypeScript API still does.
const SEALED: [&str; 51] = [
    "bootstrap",
    "bots/create",
    "bots/createFromTemplate",
    "bots/ensureWebhookSecret",
    "bots/importCreate",
    "bots/importMany",
    "bots/importPreview",
    "bots/importSetupState",
    "bots/revealWebhookSecret",
    "bots/rotateWebhookSecret",
    "bots/update",
    "capabilities/deviceFlow/poll",
    "capabilities/install",
    "capabilities/pluginParts",
    "capabilities/pluginPreview",
    "capabilities/remove",
    "externalConversations/answer",
    "groups/remove",
    "me",
    "memory/connectProvider",
    "memory/disconnectProvider",
    "memory/providerConfig",
    "memory/setDefaultScope",
    "memory/updateProvider",
    "models/credentials",
    "models/deployment/get",
    "models/disconnect",
    "models/forRole",
    "models/list",
    "models/probeOpenAiCompatible",
    "models/replaceFallback",
    "models/role",
    "models/saveModelSettings",
    "models/setBackups",
    "models/setDefault",
    "models/setRole",
    "organizations/members/remove",
    "pages/get",
    "pages/setVisibility",
    "preferences/adoptTimezone",
    "preferences/update",
    "routines/create",
    "routines/update",
    "spacePolicy/save",
    "spaces/members/leave",
    "spaces/members/remove",
    "threads/answer",
    "threads/react",
    "threads/send",
    "threads/sendWithRoutines",
    "usage/limits",
];

/// Parts of the contract that read or store such secrets in all they do.
const SEALED_PARTS: [&str; 10] = [
    "agentSecrets/",
    "autoReview/",
    "botSecrets/",
    "connections/",
    "credentialProviders/",
    "mcp/defaultClients/",
    "mcp/oauth/",
    "mcp/servers/",
    "messaging/",
    "vault/",
];

/// Procedures that may add a server which runs as a command, which the TypeScript API still does
/// where that is allowed.
const COMMANDS: [&str; 3] = ["bots/importCreate", "bots/importMany", "bots/importPreview"];

/// Files in object storage, which the TypeScript API still reads and writes.
const STORED: &str = "artifacts/";
/// Procedures that delete such files with what they are of.
const STORED_WITH: [&str; 2] = ["groups/remove", "threads/clear"];

/// Procedures that may set what a routine watches, for which the TypeScript API still asks the
/// bot's apps and its computer.
const WATCHED: [&str; 2] = ["routines/create", "routines/update"];

pub struct Rpc {
    handlers: HashMap<&'static str, Handler>,
    pub services: Arc<Services>,
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Reply {
    fn value(value: &Value) -> Self {
        Self {
            status: 200,
            body: encode(value),
        }
    }

    fn refused(refused: Refused) -> Self {
        Self {
            status: refused.status,
            body: Refusal {
                code: refused.code,
                status: refused.status,
                message: &refused.message,
                data: refused.data,
            }
            .encode(),
        }
    }
}

/// The request's body and the headers that say how to read it.
pub struct Sent<'a> {
    pub content_type: Option<&'a str>,
    pub disposition: bool,
    pub body: &'a [u8],
}

impl Sent<'_> {
    /// What the procedure is given, where the body can be read.
    fn given(&self) -> Option<Value> {
        let text = String::from_utf8_lossy(self.body);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        decode_body(self.content_type, self.disposition, text).ok()
    }
}

impl Rpc {
    pub fn new(services: Arc<Services>) -> Result<Self, String> {
        let handlers: HashMap<_, _> = routes::all().collect();
        if let Some(path) = handlers
            .keys()
            .find(|path| services.contract.procedure(path).is_none())
        {
            return Err(format!("the contract has no procedure {path}"));
        }
        Ok(Self { handlers, services })
    }

    pub fn is_ported(&self, path: &str) -> bool {
        let site = &self.services.site;
        let billed = || {
            let part = BILLED_PARTS.iter().any(|part| path.starts_with(part));
            part || BILLED.contains(&path)
        };
        let sealed = || {
            let part = SEALED_PARTS.iter().any(|part| path.starts_with(part));
            part || SEALED.contains(&path)
        };
        let sold = || {
            let part = SOLD.iter().any(|part| path.starts_with(part));
            part && !NOT_SOLD.contains(&path)
        };
        let stored = path.starts_with(STORED) || STORED_WITH.contains(&path);
        let sells = site.billing || site.sells_models;
        let offers = OFFERS.contains(&path) && (sells || site.meetings || site.payment_wallet);
        let elsewhere = site.billing && billed()
            || offers
            || sells && sold()
            || site.analytics && TRACKED.iter().any(|part| path.starts_with(part))
            || site.sends_email && EMAILED.contains(&path)
            || site.bots_send_email && path == SENT_BY_BOT
            || site.apns && PUSHED.contains(&path)
            || site.meetings && MEETING.contains(&path)
            || site.protected_browser && path == PROTECTED
            || site.object_storage && stored
            || site.command_servers && COMMANDS.contains(&path)
            || site.secrets_elsewhere && sealed();
        self.handlers.contains_key(path) && !elsewhere
    }

    /// Whether what a request asks of a ported procedure is still the TypeScript API's to do.
    pub fn leaves(&self, path: &str, sent: &Sent<'_>) -> bool {
        let Some(given) = sent.given() else {
            return false;
        };
        if path.starts_with("threads/send") {
            // Pictures that are to be confirmed are held against the models of the runs.
            let files = given.at("artifactIds").as_array();
            let has_files = files.is_some_and(|files| !files.is_empty());
            return has_files && given.at("imageHandling").as_str() == Some("confirm");
        }
        WATCHED.contains(&path) && given.at("watch").is_truthy()
    }

    /// The answer to a request nobody is signed in for.
    pub fn stranger() -> Reply {
        Reply::refused(Refused::new("UNAUTHORIZED", 401, "Unauthorized"))
    }

    /// Answers a request, unless it proves to be the TypeScript API's.
    pub async fn call(
        &self,
        path: &str,
        member: Member,
        caller: &Caller,
        sent: Sent<'_>,
    ) -> Option<Reply> {
        match self.run(path, member, caller, sent).await {
            Ok(value) => Some(Reply::value(&value)),
            Err(Error::Elsewhere) => None,
            Err(error) => Some(Reply::refused(error.answer(&self.services, path))),
        }
    }

    async fn run(
        &self,
        path: &str,
        member: Member,
        caller: &Caller,
        sent: Sent<'_>,
    ) -> Result<Value, Error> {
        let (Some(procedure), Some(handler)) = (
            self.services.contract.procedure(path),
            self.handlers.get(path),
        ) else {
            return Err(Refused::new("NOT_FOUND", 404, "Not Found").into());
        };
        let given = sent.given().ok_or_else(|| {
            Refused::new("BAD_REQUEST", 400, "Malformed request. Ensure the request body is properly formatted and the 'Content-Type' header is set correctly.")
        })?;
        if member.space_paused && !WHILE_PAUSED.contains(&path) {
            let paused = ClientError::new(Kind::Forbidden, "This space is paused");
            return Err(paused.with_code("SPACE_PAUSED").into());
        }
        self.services.labs.require(path, &member.labs)?;
        let input = checked_input(&procedure, given.clone())?;
        let actor = member.actor.clone();
        let call = Call::of(&self.services, member, caller);
        let output = handler(call, input).await?;
        let output = procedure.output(output).map_err(Error::Output)?;
        if let Some(event) = procedure_event(path, &given, &output) {
            let Services { db, log, .. } = &*self.services;
            audit::record(db, log, &actor, caller, &event).await;
        }
        let signals = &self.services.signals;
        if let Some(roster) = after::roster(path, &actor, &given, &output) {
            signals.roster_changed(&roster.spaces, &roster.users);
        }
        for kind in after::space_changes(path) {
            signals.space_changed(&actor.space_id, kind);
        }
        Ok(output)
    }
}

fn checked_input(procedure: &Procedure<'_>, given: Value) -> Result<Value, Error> {
    procedure.input(given).map_err(|issues| {
        let mut refused = Refused::new("BAD_REQUEST", 400, "Input validation failed");
        refused.data = public_issues(issues);
        refused.into()
    })
}
