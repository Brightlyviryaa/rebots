//! How plugins are sorted, grouped and found. Mirrors
//! `packages/core/src/integrations/plugin-catalog.ts`.

use std::cmp::Ordering;

use rakazo_contract::value::Value;
use rakazo_core::js;
use rakazo_core::patterns::Pattern;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use crate::threads::blocks::present;

/// A plugin as people browse it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub description: String,
    pub keywords: Vec<String>,
    pub category: Option<String>,
    pub logo: Option<String>,
    pub homepage: Option<String>,
    pub domains: Vec<String>,
    pub registry: String,
    pub source: String,
    pub installed_source: String,
    pub has_connector: bool,
    pub skill_count: u32,
    /// Whether it is shown to people who did not search, where that is not a matter of course.
    pub featured: Option<bool>,
}

impl Entry {
    pub fn shown(&self) -> Value {
        let texts = |texts: &[String]| Value::from(texts.to_vec());
        present([
            ("id", self.id.as_str().into()),
            ("name", self.name.as_str().into()),
            ("displayName", self.display_name.as_str().into()),
            ("description", self.description.as_str().into()),
            ("keywords", texts(&self.keywords)),
            ("category", self.category.clone().into()),
            ("logo", self.logo.clone().into()),
            ("homepage", self.homepage.clone().into()),
            ("domains", texts(&self.domains)),
            ("registry", self.registry.as_str().into()),
            ("source", self.source.as_str().into()),
            ("installedSource", self.installed_source.as_str().into()),
            ("hasConnector", self.has_connector.into()),
            ("skillCount", self.skill_count.into()),
            (
                "featured",
                self.featured.map_or(Value::Undefined, Value::from),
            ),
        ])
        .into()
    }

    /// Those that people look for first come first, and then those that say most about themselves.
    pub fn compare(&self, other: &Self) -> Ordering {
        let rank = |entry: &Self| {
            let place = RECOMMENDED.iter().position(|name| *name == entry.name);
            let is_empty = |text: Option<&str>| text.is_none_or(str::is_empty);
            let lacks_logo = is_empty(entry.logo.as_deref());
            let lacks_words = entry.description.is_empty();
            (place.unwrap_or(RECOMMENDED.len()), lacks_logo, lacks_words)
        };
        let known = rank(self).cmp(&rank(other));
        known
            .then_with(|| js::compare(&self.display_name, &other.display_name))
            .then_with(|| js::compare(&self.id, &other.id))
    }
}

/// What the registries' own words for a kind of plugin mean here.
fn known_category(category: &str) -> Option<&'static str> {
    Some(match category {
        "productivity" => "productivity",
        "development" | "developer-tools" => "code",
        "deployment" | "monitoring" | "observability" | "security" => "ops",
        "database" => "data",
        "media" | "design" => "design",
        "marketing" => "marketing",
        "finance" => "finance",
        _ => return None,
    })
}

const NAMED: [(&str, &[&str]); 10] = [
    (
        "productivity",
        &[
            "google-drive",
            "google-calendar",
            "google-docs",
            "google-sheets",
            "google-slides",
            "outlook-calendar",
            "onedrive",
            "sharepoint",
            "todoist",
            "taskaid",
            "calendly",
            "calcom",
            "smartsheet",
            "wrike",
            "coda",
            "guru",
            "craft",
            "mem",
            "readwise",
            "trello",
            "lark",
            "feishu",
            "zoom",
            "fireflies",
            "otter",
            "fathom",
            "circleback",
            "plaud",
            "docusign",
            "typeform",
            "jotform",
            "gamma",
            "quo",
        ],
    ),
    (
        "communication",
        &[
            "gmail",
            "outlook",
            "teams",
            "whatsapp-business",
            "ringcentral-phone",
            "ringcentral-chat",
            "intercom",
            "zoho-desk",
            "x",
            "stable",
        ],
    ),
    (
        "sales",
        &[
            "salesforce",
            "salesforce-headless-360",
            "hubspot",
            "gong",
            "clay",
            "outreach",
            "amplemarket",
            "attio",
            "hunter",
            "zoho-crm",
            "highlevel",
            "pitchbook",
            "shopify-store",
            "jobber",
        ],
    ),
    (
        "marketing",
        &[
            "google-ads",
            "klaviyo",
            "customer-io",
            "mailerlite",
            "brevo",
            "semrush",
            "ahrefs",
            "lucideseo",
            "similarweb",
            "x-ads",
            "meta-ads",
            "tiktok-for-business",
            "buffer",
            "beehiiv",
            "meltwater",
            "profound",
            "helena",
            "omneky",
            "godaddy",
        ],
    ),
    (
        "finance",
        &[
            "stripe",
            "navan",
            "brex",
            "xero",
            "finance",
            "webull",
            "sp-global",
            "interactive-brokers",
            "daloopa",
            "robinhood",
            "coinbase",
            "etoro-trading",
            "x-money",
            "quickbooks-online",
            "zoho-books",
            "square",
            "finary",
        ],
    ),
    (
        "people",
        &[
            "ashby",
            "greenhouse",
            "juicebox",
            "upwork",
            "workable",
            "workday",
            "gusto",
        ],
    ),
    (
        "design",
        &[
            "figma",
            "framer",
            "excalidraw",
            "canva",
            "videogen",
            "html-css-to-image",
        ],
    ),
    ("code", &["github", "playwright", "hydrafetch"]),
    (
        "data",
        &[
            "google-cloud-bigquery",
            "power-bi",
            "databricks-genie-one",
            "posthog-mcp",
            "statsig",
        ],
    ),
    ("ops", &["vanta", "tailscale", "servicenow"]),
];

/// Brands that people look for first.
const RECOMMENDED: [&str; 16] = [
    "github",
    "stripe",
    "vercel",
    "figma",
    "hubspot",
    "salesforce",
    "sentry",
    "supabase",
    "calcom",
    "zoom",
    "datadog",
    "attio",
    "intercom",
    "cloudflare",
    "neon",
    "docusign",
];

pub fn category(name: &str, category: Option<&str>) -> Option<&'static str> {
    let named = NAMED.iter().find(|(_, names)| names.contains(&name));
    let named = named.map(|(category, _)| *category);
    named.or_else(|| known_category(category?))
}

fn words(text: &str) -> Vec<String> {
    static WORD: Pattern = Pattern::new(r"[\p{L}\p{N}]+", "u");
    let text = text.nfc().collect::<String>().to_lowercase();
    let words = WORD.every(&text, 0).into_iter();
    words.map(str::to_owned).collect()
}

/// The words someone looks for.
pub struct Query(Vec<String>);

impl Query {
    pub fn new(query: &str) -> Self {
        Self(words(query))
    }

    /// An entry of a registry's list as it is shown, if it is looked for.
    pub fn found(&self, entry: &Entry) -> Option<Entry> {
        let mut entry = entry.clone();
        let known = category(&entry.name, entry.category.as_deref());
        entry.category = known.map(str::to_owned);
        self.finds(&entry).then_some(entry)
    }

    /// Whether each of them begins a word about the plugin, or all of its words written as one.
    pub fn finds(&self, entry: &Entry) -> bool {
        if self.0.is_empty() {
            return true;
        }
        let nothing = String::new();
        let texts = [
            &entry.name,
            &entry.display_name,
            &entry.description,
            entry.category.as_ref().unwrap_or(&nothing),
        ]
        .into_iter()
        .chain(&entry.keywords)
        .chain(&entry.domains)
        .map(String::as_str);
        let words = words(&texts.collect::<Vec<_>>().join(" "));
        let joined = words.concat();
        self.0
            .iter()
            .all(|term| joined.starts_with(term) || words.iter().any(|word| word.starts_with(term)))
    }
}
