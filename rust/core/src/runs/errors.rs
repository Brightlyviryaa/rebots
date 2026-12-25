//! What a failed run tells its reader: whose problem it is, and what fixes it. Mirrors
//! `packages/core/src/runs/run-error.ts`.

use jiff::Timestamp;
use serde_json::{Map, Value, json};

use super::error_patterns as patterns;
use crate::dates::instant;
use crate::js::{json_text, length, number_text, parse_json, parse_number, prefix, trim};

const IMAGE_INPUT: [&str; 2] = [
    "This model cannot read images. Choose a model that supports images.",
    "Image input is not configured for this model.",
];
const IMAGE_LIMIT: [&str; 2] = [
    "This model's image limit is ",
    ". Send fewer images or choose another model.",
];
const SIGN_IN_EXPIRED: &str =
    "The sign-in token expired or was revoked. Connect that model provider again.";
const NO_COMPUTER_HOURS: &str = "No computer hours left.";
const INTERNAL: &str = "Internal server error";
const OUTPUT_LIMIT: &str = "The model hit its output limit before writing a response.";
const OUTPUT_CUT: &str = "The model hit its output limit before finishing its reply.";
const CONTEXT_TOO_SMALL: &str = "This model's context window is too small. Choose another model.";
const REQUIRED_CONTEXT: &str = "This request is too large for the model. Send less content or choose a model with a larger context window.";
const UNUSABLE: &str = "The model returned an unusable response. Try again.";

/// What the app says itself about a model that answered nothing usable.
const NO_OUTPUT: [&str; 2] = [
    "The tools finished, but the model did not write a final answer. Rephrase the request and try again.",
    "The model did not run the approved action. Try again.",
];
/// The same, where connecting a model fixes it.
const NO_MODEL: [&str; 4] = [
    "Connect a model in Settings before running bots.",
    "Connect your own API key in Models or choose Rakazo credits in Billing.",
    "Not enough model credits. Add credits in Billing or connect your own API key.",
    "This model has no reliable price. Connect your own API key to use it.",
];
const ADVICE: [&str; 14] = [
    "Subscribe in Billing to keep running bots.",
    "Usage limit reached. Contact support to continue.",
    "Too many computer requests. Try again later.",
    "Computers are unavailable right now. Try again later.",
    "Your computer provider account needs an active plan or more credit.",
    "The computer stopped responding. Try again.",
    "The computer did not start. Try again.",
    "This computer's system is damaged. Recover the computer to rebuild it.",
    "This computer's files are too large for it to start. Recover the computer to start again from its last save.",
    "This computer stopped working. Recover the computer to rebuild it.",
    "The originating conversation no longer authorizes this task.",
    "Stopped. This stayed queued without starting.",
    "Stopped. This was still waiting for you on the screen.",
    "Stopped. This was still waiting for an answer.",
];
/// The same, where another model or less content fixes it.
const TOO_SMALL: [&str; 3] = [
    CONTEXT_TOO_SMALL,
    "This connection's request limit is too small. Choose another model.",
    "This server's tool result does not fit the model. Turn off Keep tool results whole for that server, or choose another model.",
];

/// The one action that fixes a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery {
    Connection,
    SignIn,
    Model,
    Plan,
}

impl Recovery {
    pub fn name(self) -> &'static str {
        match self {
            Self::Connection => "connection",
            Self::SignIn => "signIn",
            Self::Model => "model",
            Self::Plan => "plan",
        }
    }
}

/// Whose problem a failed run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Key,
    Credit,
    Spending,
    Rate,
    Auth,
    Access,
    Model,
    Context,
    Output,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Credit => "credit",
            Self::Spending => "spending",
            Self::Rate => "rate",
            Self::Auth => "auth",
            Self::Access => "access",
            Self::Model => "model",
            Self::Context => "context",
            Self::Output => "output",
        }
    }
}

/// Which limit a provider says was hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Request,
    Context,
    Output,
}

impl Limit {
    fn summary(self) -> &'static str {
        match self {
            Self::Request => {
                "The model provider rejected the request as too large. Send less content or choose another model."
            }
            Self::Context => {
                "This conversation is too long for the model. Retrying won't help. Start a new chat or shorten your message."
            }
            Self::Output => CONTEXT_TOO_SMALL,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RunError {
    pub summary: String,
    pub details: String,
    pub recovery: Option<Recovery>,
    /// Whether the same model may do it, even where another action is offered.
    pub retry_may_help: bool,
    pub resets_at: Option<i64>,
    pub kind: Option<Kind>,
    pub period: Option<&'static str>,
    pub status: Option<u16>,
    /// The provider's own message, out of its JSON.
    pub provider_message: Option<String>,
}

impl RunError {
    fn new(summary: impl Into<String>, details: &str) -> Self {
        Self {
            summary: summary.into(),
            details: details.into(),
            ..Self::default()
        }
    }

    fn fixed_by(mut self, recovery: Recovery) -> Self {
        self.recovery = Some(recovery);
        self
    }

    fn of(mut self, kind: Kind) -> Self {
        self.kind = Some(kind);
        self
    }

    fn told(mut self, told: &Told) -> Self {
        self.status = told.status;
        self.provider_message = Some(told.message.clone());
        self
    }
}

/// What a run's saved error holds when its backup models did not help either.
pub struct Fallback {
    pub primary: String,
    pub backups: Vec<Backup>,
}

pub struct Backup {
    pub provider: String,
    pub model: String,
    /// Whether it was asked. One that was not could not be used for the request.
    pub failed: bool,
    pub reason: String,
}

impl Fallback {
    pub fn text(&self) -> String {
        let backups = self.backups.iter().map(|backup| {
            json!({
                "provider": backup.provider,
                "modelId": backup.model,
                "status": if backup.failed { "failed" } else { "skipped" },
                "reason": backup.reason,
            })
        });
        json_text(&json!({
            "modelFallbackVersion": 1,
            "primaryError": self.primary,
            "backups": backups.collect::<Value>(),
        }))
    }

    pub fn read(details: &str) -> Option<Self> {
        let saved: Value = parse_json(trim(details)).ok()?;
        if saved.get("modelFallbackVersion")?.as_f64() != Some(1.0) {
            return None;
        }
        let text = |value: &Value, name: &str| value.get(name)?.as_str().map(str::to_owned);
        let backups = saved.get("backups")?.as_array()?.iter().map(|backup| {
            Some(Backup {
                provider: text(backup, "provider")?,
                model: text(backup, "modelId")?,
                failed: match text(backup, "status")?.as_str() {
                    "failed" => true,
                    "skipped" => false,
                    _ => return None,
                },
                reason: text(backup, "reason")?,
            })
        });
        let backups: Vec<Backup> = backups.collect::<Option<_>>()?;
        (!backups.is_empty()).then_some(Self {
            primary: text(&saved, "primaryError")?,
            backups,
        })
    }
}

type Record = Map<String, Value>;

fn record(value: Option<&Value>) -> Record {
    value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

fn parsed(text: &str) -> Record {
    match parse_json(text) {
        Ok(Value::Object(record)) => record,
        _ => Record::new(),
    }
}

fn text<'a>(record: &'a Record, name: &str) -> Option<&'a str> {
    record.get(name)?.as_str()
}

/// What a provider told, out of the status and the JSON around it.
struct Told {
    record: Record,
    payload: Record,
    message: String,
    status: Option<u16>,
}

impl Told {
    fn read(details: &str) -> Self {
        // "429: {...}", "HTTP 503 unavailable", or "<provider> API error (429): {...}".
        let start = patterns::PREFIX.find(details);
        let body = start.as_ref().map_or(details, |start| start.rest(details));
        let record = parsed(body);
        let error = self::record(record.get("error"));
        let mut payload = if error.is_empty() { &record } else { &error }.clone();
        // Gateways in front of Google pass its own error on as a JSON string.
        let inner = text(&payload, "message").map(parsed);
        let inner = self::record(inner.as_ref().and_then(|inner| inner.get("error")));
        if !inner.is_empty() {
            payload = inner;
        }
        let message = text(&payload, "message").unwrap_or(body).to_owned();
        let written = start.and_then(|start| start.group(1).or_else(|| start.group(2)));
        let named = [
            record.get("status"),
            record.get("code"),
            error.get("status"),
            payload.get("status"),
            payload.get("code"),
            payload.get("httpCode"),
        ];
        let named = named.into_iter().flatten().filter_map(|value| match value {
            Value::String(text) => parse_number(text),
            value => value.as_f64(),
        });
        let named: Vec<f64> = named.collect();
        let mut all = written
            .as_deref()
            .and_then(parse_number)
            .into_iter()
            .chain(named);
        let is_status = |value: &f64| value.fract() == 0.0 && (100.0..=599.0).contains(value);
        let status = all.find(is_status).map(|status| status as u16);
        // Bedrock names what it refused instead of a status.
        let denied = || patterns::ACCESS_DENIED.is_in(details).then_some(403);
        let status = status.or_else(denied);
        Self {
            status,
            record,
            payload,
            message,
        }
    }

    fn metadata(&self) -> Record {
        let own = self.payload.get("metadata").filter(|own| !own.is_null());
        record(own.or_else(|| self.record.get("metadata")))
    }

    fn param(&self) -> Option<&str> {
        text(&self.payload, "param")
    }

    fn is_paused(&self) -> bool {
        self.status == Some(409) && patterns::ENDPOINT_PAUSED.is_in(&self.message)
    }

    /// The limit of the request the provider says was hit.
    fn limit(&self) -> Option<Limit> {
        match self.status {
            Some(413) => return Some(Limit::Request),
            None | Some(400 | 422) => {}
            _ => return None,
        }
        let metadata = self.metadata();
        let raw = metadata.get("raw");
        let upstream = record(raw);
        let inner = record(upstream.get("error"));
        let all = [&self.payload, &upstream, &inner];
        if all
            .iter()
            .any(|one| text(one, "param").is_some_and(is_output_limit))
        {
            return Some(Limit::Output);
        }
        let codes = all
            .iter()
            .flat_map(|one| [text(one, "code"), text(one, "type")]);
        let codes: Vec<&str> = codes.flatten().collect();
        if codes
            .iter()
            .any(|code| patterns::EXPLICIT_SIZE_REFUSAL.is_in(code))
        {
            return Some(Limit::Context);
        }
        let mut messages = vec![self.message.as_str()];
        messages.extend(raw.and_then(Value::as_str));
        messages.extend(all.iter().filter_map(|one| text(one, "message")));
        let is_other = |text: &&str| {
            patterns::PROVIDER_RATE_LIMIT.is_in(text) || patterns::PROVIDER_QUOTA_SIGNAL.is_in(text)
        };
        let malformed = &patterns::MALFORMED_TOOL_CALL_ARGUMENTS;
        if messages.iter().any(|text| malformed.is_in(text))
            || codes.iter().chain(&messages).any(is_other)
        {
            return None;
        }
        let refusal = match self.status {
            None => &patterns::STATUSLESS_CONTEXT_REFUSAL,
            Some(_) => &patterns::PROVIDER_CONTEXT_OVERFLOW,
        };
        let is_refused = messages.iter().any(|text| refusal.is_in(text));
        is_refused.then_some(Limit::Context)
    }

    /// Everything that hints at what went wrong.
    fn signals(&self, metadata: &Record) -> String {
        // Where a record is left out it is because the answer had none, or something else there.
        let metadata = json_text(&Value::Object(metadata.clone()));
        let details = self.payload.get("details").map(json_text);
        let mut signals = vec![self.message.clone(), metadata, details.unwrap_or_default()];
        for name in ["type", "code", "status", "param"] {
            signals.extend(match self.payload.get(name) {
                Some(Value::String(text)) => Some(text.clone()),
                Some(Value::Number(number)) => number.as_f64().map(number_text),
                _ => None,
            });
        }
        signals.join(" ")
    }
}

fn is_output_limit(param: &str) -> bool {
    patterns::OUTPUT_LIMIT_PARAM.is_in(param)
}

/// What a provider refused about a request.
pub struct Rejection {
    pub status: Option<u16>,
    pub limit: Option<Limit>,
    /// Whether the endpoint has to be resumed first.
    pub is_paused: bool,
}

pub fn rejection(details: &str) -> Rejection {
    let told = Told::read(trim(details));
    Rejection {
        status: told.status,
        limit: told.limit(),
        is_paused: told.is_paused(),
    }
}

/// Whether the arguments the model wrote for a tool were not valid JSON.
pub fn is_malformed_tool_call(details: &str) -> bool {
    let malformed = &patterns::MALFORMED_TOOL_CALL_ARGUMENTS;
    let details = trim(details);
    let start = patterns::PROVIDER_ERROR_PREFIX.find(details);
    let body = start.map_or(details, |start| start.rest(details));
    if malformed.is_in(body) {
        return true;
    }
    let record = parsed(body);
    let error = self::record(record.get("error"));
    let own = error.get("message").filter(|own| !own.is_null());
    let message = own
        .or_else(|| record.get("message"))
        .and_then(Value::as_str);
    message.is_some_and(|message| malformed.is_in(message))
}

/// The longest moment a `Date` holds.
const LAST: f64 = 8.64e15;

/// When a provider's rate limit is over, as its error or a header copied into it says.
pub fn rate_limit_resets_at(details: &str, now: i64) -> Option<i64> {
    let written = |pattern: &crate::patterns::Pattern| pattern.find(details)?.group(1);
    let epoch = written(&patterns::RESET_EPOCH).and_then(|epoch| {
        let scale = if epoch.len() > 10 { 1.0 } else { 1_000.0 };
        Some(parse_number(&epoch)? * scale)
    });
    let at = match epoch {
        Some(epoch) => epoch,
        None => now as f64 + parse_number(&written(&patterns::RESET_DELAY)?)? * 1_000.0,
    };
    (at <= LAST && at > now as f64).then_some(at as i64)
}

/// The same, where that is so far off that it is a quota to wait out.
fn quota_resets_at(details: &str, now: i64) -> Option<i64> {
    rate_limit_resets_at(details, now).filter(|at| at - now > 60 * 60_000)
}

/// The moment a provider says a limit resets on, when that is a real one to come.
fn written_reset(told: &Told, metadata: &Record, now: i64) -> Option<i64> {
    let given = |record: &Record, name: &str| record.get(name).filter(|at| !at.is_null()).cloned();
    let reset = patterns::RESET.find(&told.message);
    let reset = reset.and_then(|found| found.group(1)).map(Value::from);
    let reset = reset
        .or_else(|| given(metadata, "reset_at"))
        .or_else(|| given(metadata, "reset"))
        .or_else(|| given(&told.payload, "reset_at"))
        .or_else(|| given(&told.payload, "reset"))?;
    let reset = reset
        .as_str()
        .filter(|text| patterns::RESET_DATE.is_in(text))?;
    let at = match reset.split_once('T') {
        Some(_) => instant(reset),
        None => instant(&format!("{reset}T00:00Z")),
    };
    at.filter(|at| *at > now)
}

/// "Jan 5". The calendar repeats every 400 years, so a year too far to be held has its days too.
fn short_day(at: i64) -> String {
    const CYCLE_MS: i64 = 146_097 * 86_400_000;
    let moment = Timestamp::from_millisecond(at.rem_euclid(CYCLE_MS)).unwrap_or_default();
    moment.strftime("%b %-d").to_string()
}

fn limit_period(told: &Told, metadata: &Record) -> &'static str {
    let named = |name: &str| match name.to_ascii_lowercase().as_str() {
        "daily" | "day" => Some("daily"),
        "weekly" => Some("weekly"),
        "monthly" => Some("monthly"),
        _ => None,
    };
    // Some answers name the period in a field of its own.
    let own = told.payload.get("limit").filter(|limit| !limit.is_null());
    let own = own
        .or_else(|| metadata.get("limit"))
        .and_then(Value::as_str);
    let written = patterns::PERIOD.find(&told.message);
    let written = written.and_then(|found| (1..=3).find_map(|index| found.group(index)));
    let own = own.filter(|own| patterns::NAMED_PERIOD.is_in(own));
    written.as_deref().or(own).and_then(named).unwrap_or("none")
}

fn limit_summary(provider: &str, kind: Kind, period: &str) -> String {
    let period = match period {
        "none" => String::new(),
        period => format!("{period} "),
    };
    match kind {
        Kind::Key => format!("{provider} key hit its {period}limit."),
        Kind::Credit => format!("{provider} reached its {period}credit limit."),
        _ => format!("{provider} reached its {period}spending limit."),
    }
}

/// What the app itself wrote, or nothing where the text comes from a provider.
fn own(details: &str, told: &str) -> Option<RunError> {
    let said = || RunError::new(told, details);
    if IMAGE_INPUT.contains(&told) {
        return Some(said().fixed_by(Recovery::Model).of(Kind::Model));
    }
    let [before, after] = IMAGE_LIMIT;
    let limit = told
        .strip_prefix(before)
        .and_then(|rest| rest.strip_suffix(after));
    let is_number = |limit: &&str| !limit.is_empty() && limit.bytes().all(|b| b.is_ascii_digit());
    if let Some(limit) = limit.filter(is_number).and_then(parse_number) {
        let summary = format!("{before}{}{after}", number_text(limit));
        let error = RunError::new(summary, details);
        return Some(error.fixed_by(Recovery::Model).of(Kind::Context));
    }
    None
}

fn own_advice(details: &str, told: &str) -> Option<RunError> {
    let said = |summary: &str| RunError::new(summary, details);
    let too_large = |summary| said(summary).fixed_by(Recovery::Model).of(Kind::Context);
    Some(match told {
        _ if told.starts_with(NO_COMPUTER_HOURS) => said(details).fixed_by(Recovery::Plan),
        SIGN_IN_EXPIRED => {
            said("Your model provider signed you out. Sign in again to keep using it.")
                .fixed_by(Recovery::SignIn)
        }
        _ if NO_OUTPUT.contains(&told) => said(details).of(Kind::Output),
        _ if NO_MODEL.contains(&told) => said(told).fixed_by(Recovery::Connection),
        _ if ADVICE.contains(&told) => said(details),
        INTERNAL => said("Something went wrong. Try again."),
        OUTPUT_CUT => said(told).fixed_by(Recovery::Model).of(Kind::Output),
        _ if TOO_SMALL.contains(&told) => too_large(told),
        REQUIRED_CONTEXT | "Required context exceeds the model context budget" => {
            too_large(REQUIRED_CONTEXT)
        }
        _ if patterns::MALFORMED_KEY_HEADER.is_in(told) => {
            said("Your model provider rejected the API key. Check your connection settings.")
                .fixed_by(Recovery::Connection)
                .of(Kind::Auth)
        }
        _ => return None,
    })
}

/// Sorts what went wrong with a run, and says it without the provider's diagnostics, which stay
/// in `details`. `recovery` is the one action that fixes the failure; one that may pass has none.
pub fn normalize(details: &str, now: i64) -> RunError {
    let trimmed = trim(details);
    if let Some(error) = own(details, trimmed) {
        return error;
    }
    if let Some(Fallback { primary, backups }) = Fallback::read(trimmed) {
        let error = normalize(&primary, now);
        let failed = backups.iter().any(|backup| backup.failed);
        let skipped = backups.iter().any(|backup| !backup.failed);
        let backed = match (failed, skipped) {
            (true, true) => "Backup models failed or were unavailable for this request.",
            (true, false) => "Your backup models also failed.",
            _ => "No backup model was usable for this request.",
        };
        // A line for each model instead of the JSON that was saved.
        let lines = backups.iter().map(|backup| {
            let Backup {
                provider,
                model,
                reason,
                ..
            } = backup;
            format!("\n{provider} {model}: {reason}")
        });
        return RunError {
            summary: format!("{} {backed}", error.summary),
            details: primary + &lines.collect::<String>(),
            // The first model's message alone would hide the others.
            provider_message: None,
            ..error
        };
    }
    if let Some(error) = own_advice(details, trimmed) {
        return error;
    }
    let told = Told::read(trimmed);
    let message = told.message.as_str();
    if let Some(limit) = told.limit() {
        let error = RunError::new(limit.summary(), details).told(&told);
        return error.fixed_by(Recovery::Model).of(Kind::Context);
    }
    if patterns::MODEL_REQUEST_BLOCKED.is_in(message) {
        let blocked =
            "The model provider blocked this request. Rephrase it or choose another model.";
        let error = RunError::new(blocked, details).told(&told);
        return error.fixed_by(Recovery::Model).of(Kind::Output);
    }
    let malformed =
        is_malformed_tool_call(message) || (message != trimmed && is_malformed_tool_call(trimmed));
    // The provider's content filter refused the conversation.
    let is_filtered = text(&told.payload, "code") == Some("data_inspection_failed");
    // These can quote text that mentions a timeout or a quota.
    if trimmed == OUTPUT_LIMIT
        || patterns::MODEL_OUTPUT_FAILURE.is_in(trimmed)
        || patterns::MODEL_OUTPUT_FAILURE.is_in(message)
        || malformed
        || is_filtered
    {
        let error = RunError::new(UNUSABLE, details).told(&told);
        return RunError {
            // A reply cut at the output limit would be cut there again.
            retry_may_help: (malformed || patterns::MODEL_GARBLED_OUTPUT.is_in(message))
                && !is_filtered
                && !patterns::MODEL_OUTPUT_LIMIT_REACHED.is_in(message),
            ..error.fixed_by(Recovery::Model).of(Kind::Output)
        };
    }
    refused(details, trimmed, &told, now).told(&told)
}

fn refused(details: &str, trimmed: &str, told: &Told, now: i64) -> RunError {
    let Told {
        payload,
        message,
        status,
        ..
    } = told;
    let status = *status;
    let metadata = told.metadata();
    let signals = told.signals(&metadata);
    let signals = signals.as_str();
    let is_fault = status.is_some_and(|status| status >= 500);
    let provider = if patterns::OPENROUTER.is_in(signals) {
        "Your OpenRouter"
    } else if patterns::OPENAI.is_in(signals) {
        "Your OpenAI"
    } else if patterns::ANTHROPIC.is_in(signals) {
        "Your Anthropic"
    } else {
        "Your model provider"
    };
    let said = |rest: &str| RunError::new(format!("{provider}{rest}"), details);
    let plain = |summary: &str| RunError::new(summary, details);
    let limited = || said(" is rate limiting requests. Try again shortly.").of(Kind::Rate);
    let unknown = "The model provider returned an error.";
    // One that is over hours from now is a quota to wait out, not a short rate limit.
    let quota = status.filter(|status| *status == 429);
    let quota = quota.and_then(|_| quota_resets_at(trimmed, now));

    if told.is_paused() {
        let paused =
            "The model endpoint is paused. Resume it with your provider or choose another model.";
        return plain(paused).fixed_by(Recovery::Model).of(Kind::Model);
    }
    if quota.is_none()
        && (status == Some(429) || patterns::PROVIDER_RATE_LIMIT.is_in(signals))
        // OpenAI's limits a minute link to billing as a way to raise them.
        && (!patterns::FINANCIAL_QUOTA.is_in(signals) || patterns::PER_MINUTE.is_in(signals))
    {
        return limited();
    }
    if status == Some(402) || quota.is_some() || patterns::SPENT.is_in(signals) {
        // OpenRouter names the limit that was hit.
        let source = text(&metadata, "limit_source").filter(|source| !source.is_empty());
        let is_key = match source {
            Some(source) => source.contains("key_limit"),
            None => patterns::KEY_LIMIT.is_in(signals),
        };
        // Another key helps where one hit its limit; an account without money needs another model.
        let (kind, recovery) = if is_key {
            (Kind::Key, Recovery::Connection)
        } else if patterns::CREDIT_LIMIT.is_in(signals) {
            (Kind::Credit, Recovery::Model)
        } else {
            (Kind::Spending, Recovery::Model)
        };
        let period = limit_period(told, &metadata);
        let mut summary = limit_summary(provider, kind, period);
        let resets_at = written_reset(told, &metadata, now).or(quota);
        if let Some(at) = resets_at {
            summary = format!("{summary} Resets {}.", short_day(at));
        }
        let error = plain(&summary).fixed_by(recovery).of(kind);
        return RunError {
            period: Some(period),
            resets_at,
            ..error
        };
    }
    if told.param().is_some_and(is_output_limit) {
        let error = plain(Limit::Output.summary());
        return error.fixed_by(Recovery::Model).of(Kind::Context);
    }
    if patterns::PROVIDER_CONTEXT_OVERFLOW.is_in(signals) {
        let error = plain(Limit::Context.summary());
        return error.fixed_by(Recovery::Model).of(Kind::Context);
    }
    if status == Some(429) {
        return limited();
    }
    if status == Some(401)
        // A personal access token where the provider takes only its own sign-in.
        || (!is_fault && patterns::ACCESS_TOKEN.is_in(signals))
        || ((status == Some(403) || patterns::KEY_REFUSED.is_in(signals))
            && patterns::AUTH.is_in(signals))
    {
        let error = said(" rejected the API key. Check your connection settings.");
        return error.fixed_by(Recovery::Connection).of(Kind::Auth);
    }
    if status == Some(403)
        || text(payload, "code") == Some("model_terms_required")
        || (status == Some(400) && patterns::NOT_INCLUDED.is_in(message))
        || (!is_fault && patterns::TRAINS.is_in(message))
    {
        // The key works, but the account, its plan or its privacy settings leave the model out.
        let error = said(" denied access to this model.");
        return error.fixed_by(Recovery::Model).of(Kind::Access);
    }
    if matches!(status, Some(404 | 410))
        || told.param() == Some("model")
        || patterns::MODEL_NOT_FOUND.is_in(signals)
        || (!is_fault && patterns::MODEL_UNAVAILABLE.is_in(message))
    {
        let error = said(" can't run this model.");
        return error.fixed_by(Recovery::Model).of(Kind::Model);
    }
    if matches!(status, Some(502 | 503 | 529))
        || (status.is_none() && patterns::DRAINING.is_in(signals))
        || patterns::OVERLOADED.is_in(signals)
    {
        let error = said(" is overloaded right now. Try again in a moment.");
        return RunError {
            retry_may_help: true,
            ..error.fixed_by(Recovery::Model)
        };
    }
    if patterns::CONNECTION_ERROR.is_in(trim(message))
        || patterns::UNREACHABLE_MODEL_SERVER.is_in(signals)
        // A gateway that answered was reached, whatever it quotes of its own upstream.
        || (status.is_none() && patterns::CONNECT_TIMEOUT.is_in(signals))
    {
        return said(" couldn't be reached. Check that it's running.");
    }
    if matches!(status, Some(408 | 504)) || patterns::TIMED_OUT.is_in(signals) {
        return said(" took too long to respond. Try again.");
    }
    let is_effort =
        text(payload, "type") == Some("invalid_request_error") && patterns::EFFORT.is_in(message);
    // A gateway's upstream refused the request; another model avoids that upstream.
    let is_upstream = message == "Provider returned error"
        && text(&metadata, "provider_name").is_some_and(|name| !trim(name).is_empty());
    if status == Some(400) && (is_effort || is_upstream) {
        return plain(unknown).fixed_by(Recovery::Model);
    }
    if patterns::MODEL_OUTPUT_LIMIT_REACHED.is_in(message) {
        return plain(UNUSABLE).fixed_by(Recovery::Model).of(Kind::Output);
    }
    plain(unknown)
}

const SHOWN: usize = 300;

/// The reason a run failed, short enough to show, or nothing where there is none.
pub fn shown(error: Option<&str>, now: i64) -> Option<String> {
    let error = trim(error?);
    if error.is_empty() {
        return None;
    }
    // Each model's is cut on its own, so that the whole can still be read.
    let Some(mut fallback) = Fallback::read(error) else {
        return Some(cut(error, now));
    };
    fallback.primary = cut(&fallback.primary, now);
    for backup in &mut fallback.backups {
        backup.reason = cut(&backup.reason, now);
    }
    Some(fallback.text())
}

fn cut(message: &str, now: i64) -> String {
    if length(message) <= SHOWN {
        return message.to_owned();
    }
    let error = normalize(message, now);
    let told = error.provider_message.as_deref().unwrap_or_default();
    if error.status == Some(409) && patterns::ENDPOINT_PAUSED.is_in(told) {
        return "409: The model endpoint is paused.".into();
    }
    let is_context = error.kind == Some(Kind::Context);
    if is_context && rejection(message).limit == Some(Limit::Output) {
        return CONTEXT_TOO_SMALL.into();
    }
    // JSON that is cut cannot be read again, so the status that decides what helps goes first.
    let retries = error.retry_may_help && error.kind != Some(Kind::Output);
    let status = error.status.filter(|status| *status == 413 || retries);
    let status = status.map(|status| format!("{status}: "));
    let status = status.filter(|status| !message.starts_with(status.trim_end()));
    let whole = format!("{}{message}", status.unwrap_or_default());
    let excerpt = format!("{}…", prefix(&whole, SHOWN));
    let still = || normalize(&excerpt, now).kind == Some(Kind::Context);
    if is_context && error.status != Some(413) && !still() {
        return REQUIRED_CONTEXT.into();
    }
    excerpt
}
