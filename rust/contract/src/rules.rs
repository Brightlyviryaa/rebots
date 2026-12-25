//! The checks and conversions the contract writes as code.
//!
//! `generated/rules.json` holds the TypeScript of each, under a name made from that text. A rule
//! that changes gets a new name, so the contract does not load until its Rust version is looked at
//! again. Constants come from the contract itself, through [`Scope`].

mod chat;
mod connections;
mod routines;
mod shapes;
mod text;

use crate::check::Path;
use crate::schema::{Contract, NodeId};
use crate::value::{Object, Value};

pub(crate) type Refine = fn(&Value, &Scope) -> bool;
pub(crate) type SuperRefine = fn(&Value, &Scope, &mut Found);
pub(crate) type Transform = fn(&Value, &Scope, &mut Found) -> Value;

/// What a rule may read besides its value.
pub(crate) struct Scope<'a> {
    pub contract: &'a Contract,
    pub given: &'a Object,
}

impl Scope<'_> {
    fn text(&self, name: &str) -> &str {
        self.given
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    fn number(&self, name: &str) -> f64 {
        self.given
            .get(name)
            .and_then(Value::as_number)
            .unwrap_or_default()
    }

    fn list(&self, name: &str) -> impl Iterator<Item = &str> + Clone {
        let items = self.given.get(name).and_then(Value::as_array);
        items.unwrap_or_default().iter().filter_map(Value::as_str)
    }

    /// Whether text matches a pattern the contract names.
    fn matches(&self, name: &str, text: &str) -> bool {
        let Some([Value::String(source), _]) = self.given.get(name).and_then(Value::as_array)
        else {
            return false;
        };
        text::matches(source, text)
    }

    fn schema(&self, name: &str) -> Option<NodeId> {
        let number = self.given.get(name)?.at("node").as_number()?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Some(number as NodeId)
    }

    /// What a schema the contract names says is wrong.
    fn refusals(&self, name: &str, value: &Value) -> Vec<String> {
        let Some(id) = self.schema(name) else {
            return vec!["Invalid input".into()];
        };
        let issues = self.contract.check(id, value, Vec::new()).issues;
        issues
            .iter()
            .map(|issue| issue.message().to_owned())
            .collect()
    }
}

/// What a rule found wrong: its message, if it has one, and where.
#[derive(Default)]
pub(crate) struct Found(pub Vec<(Option<String>, Path)>);

impl Found {
    fn say(&mut self, message: impl Into<String>, path: Path) {
        self.0.push((Some(message.into()), path));
    }

    /// At one property.
    fn at(&mut self, key: &str, message: impl Into<String>) {
        self.say(message, vec![key.into()]);
    }

    fn silent(&mut self, path: Path) {
        self.0.push((None, path));
    }
}

pub(crate) fn overwrite(id: &str) -> Option<fn(&str) -> String> {
    Some(match id {
        "a21aa248f1" => str::to_lowercase,
        "da06e05e67" => |text| rakazo_core::js::trim(text).to_owned(),
        _ => return None,
    })
}

pub(crate) fn transform(id: &str) -> Option<Transform> {
    Some(match id {
        "00a06c54aa" => shapes::or_nothing,
        "0b21dc23ec" => connections::sync_host,
        "1a82caed71" => text::one_line,
        "712bbdc37e" => shapes::shown_value_trimmed,
        "40cb75ddc3" => connections::other_site,
        "8f9e8677f8" => shapes::current_tool_names,
        "ca95e0c8ae" => shapes::trimmed_names,
        "cec2036ecc" => text::without_separators,
        "dd24c07213" => shapes::current_labs,
        "e330e291de" => text::lowercase_domain,
        _ => return None,
    })
}

pub(crate) fn refine(id: &str) -> Option<Refine> {
    Some(match id {
        "006f0b631e" => |value, _| value.at("value").as_str() != Some(""),
        "0452d84f2a" => shapes::voip_app_has_token,
        "056c7eeea0" => shapes::windows_unless_unavailable,
        "0c9a61d1bb" => chat::answers_question,
        "0dbb07c6aa" => |value, _| {
            value
                .as_str()
                .is_some_and(text::is_authenticator_key_or_none)
        },
        "0f0693c6a2" => {
            |value, scope| shapes::json_length(value) <= scope.number("BOT_SECRET_VALUE_MAX_LENGTH")
        }
        "0fcedc5c9e" => shapes::event_ends_after_start,
        "16e882e302" => shapes::page_state_values,
        "1a1bcb0d6f" => connections::https_without_port,
        "1af8f48401" => |value, _| shapes::size(value) > 0,
        "1edbd43fd4" => shapes::sets_something,
        "1fcd87ed8e" => connections::https_without_login,
        "204041d3dc" => |value, scope| !starts_with(value, scope.text("AVATAR_DESIGNER_PREFIX")),
        "20c22fd31b" => |value, scope| shapes::at_most(value, scope.number("PAGE_IMAGES_MAX")),
        "2500a0fa80" => |value, _| value.as_str() != Some("__proto__"),
        "260c471456" => |value, _| either(value, "pageId", "collectionId"),
        "27d135a2ad" => shapes::remembers_login,
        "3128d9c3af" => {
            |value, scope| shapes::json_fits(value, scope.number("PAGE_STATE_MAX_BYTES"))
        }
        "317e21834b" => |value, _| shapes::at_most(value, 50.0),
        "33308335c6" => {
            |value, scope| shapes::json_fits(value, scope.number("MAX_MCP_ARGUMENT_BYTES"))
        }
        "36a7628db6" => {
            |value, scope| shapes::at_most(value, scope.number("ROUTINE_EVENT_WHERE_MAX"))
        }
        "4197bb7547" => |value, _| shapes::at_most(value, 60.0),
        "49d3b652d3" | "57d196c119" => |value, _| !trimmed(value).is_empty(),
        "4bec5286f7" => text::settable_header,
        "52280c2b6e" => text::free_email_name,
        "556adb9137" => shapes::calendar_range,
        "57d463bdaa" => {
            |value, _| !(truthy(value, "credentialId") && truthy(value, "creditOfferingId"))
        }
        "58037f05cd" => connections::web_address,
        "5c637e5e2c" => {
            |value, scope| !starts_with(value, scope.text("BOT_TEMPLATE_IMPORT_KEY_PREFIX"))
        }
        "619e982ef1" | "e1b698791e" => text::time_zone,
        "633b93ed9c" => |value, _| {
            let positive = |key| value.at(key).as_number().is_some_and(|number| number > 0.0);
            positive("creditCents") || positive("freeMonths")
        },
        "6894c02e17" => |value, _| any_set(value, &["read", "archived"]),
        "6b58d451c9" => |value, _| {
            unique(value, |field| {
                field
                    .at("label")
                    .as_str()
                    .unwrap_or_default()
                    .to_lowercase()
            })
        },
        "770e1ca79a" => |value, _| {
            !trimmed(value.at("subject")).is_empty() || !trimmed(value.at("body")).is_empty()
        },
        "776c6aba14" => connections::connection_tool_value,
        "7ebf547ce8" => connections::credential_origin,
        "8be79d90ad" => |value, scope| text::bytes(value) <= scope.number("MAX_SKILL_FILE_BYTES"),
        "8fea83fdcd" => text::card_number,
        "9c6d025633" => connections::oauth_parameters,
        "9fb67a4252" => |value, _| !value.as_str().is_some_and(|text| text.contains("..")),
        "9fd8312eb3" => text::plain_content,
        "ad73942635" => |value, _| {
            unique(value.at("fields"), |field| {
                trimmed(field.at("label")).to_lowercase()
            })
        },
        "a8caaa6298" => |value, _| is_null(value, "credentialId") == is_null(value, "modelId"),
        "aa9b107668" => text::avatar,
        "aae686945b" => {
            |value, scope| shapes::at_most(value, scope.number("TOOL_QUESTION_FIELDS_MAX"))
        }
        "b0011dfed4" => connections::public_dns_name,
        "b3ab0a940e" => shapes::within_a_month,
        "b4815155c6" => |value, _| starts_with(value, "https://"),
        "b8039493d5" => |value, _| {
            let settings = [
                "avatarStyle",
                "botAvatarSet",
                "chatPreferences",
                "timezone",
                "locale",
                "labToggle",
                "dismissChangelogIds",
            ];
            any_set(value, &settings)
        },
        "bc76a33ad2" | "d2f3283503" => {
            |value, _| unique(value, |item| item.as_str().unwrap_or_default().to_owned())
        }
        "c7602980eb" => {
            |value, _| value.at("scope").as_str() == Some("space") || !is_null(value, "size")
        }
        "c913d56e1d" => text::skill_file_path,
        "ce56b59df6" => text::printable_path,
        "d3496054dd" => text::model_header,
        "d6cd8011a3" => |value, scope| shapes::at_most(value, scope.number("PAGE_STATE_MAX_KEYS")),
        "c05de05ad1" | "d97fe3199b" => |value, _| {
            value
                .as_object()
                .is_some_and(|value| value.values().any(Value::is_truthy))
        },
        "da0445862f" => connections::same_origin_path,
        "dad3b4efe6" => shapes::arguments_fit,
        "deeea12ff5" => |value, _| unique(value, |label| trimmed(label).to_lowercase()),
        "df4f90e4fd" => |value, _| {
            truthy(value, "expoToken")
                || (value.at("platform").as_str() == Some("ios") && truthy(value, "voipToken"))
        },
        "e58cbdf2e9" => {
            |value, scope| shapes::at_most(value, scope.number("AGENT_IMPORT_MAX_FILES"))
        }
        "e60816989d" => |value, _| connections::output_leaves_room(value),
        "ecc654a364" => |value, _| either(value, "id", "ref"),
        "f325768c1f" => shapes::header_names,
        "f3a97a8d1b" => |value, _| !value.as_str().is_some_and(|text| text.contains('\0')),
        "f5e9ee6210" => |value, _| any_set(value, &["name", "ticketPrefix"]),
        "fe52ab14e2" => text::import_path,
        _ => return None,
    })
}

pub(crate) fn super_refine(id: &str) -> Option<SuperRefine> {
    Some(match id {
        "0a3a4e330b" => connections::backup_models,
        "15a4dfccdc" => chat::side_thread_has_bot,
        "1acc235031" => |value, _, found| {
            if !truthy(value, "skillId") && trimmed(value.at("name")).is_empty() {
                found.at("skillId", "Provide skillId or name");
            }
        },
        "2ab177fd12" => chat::message,
        "2f2e0ad088" => |value, _, found| {
            if value.at("mode").as_str() == Some("rollup") && value.at("rollupHours").is_undefined()
            {
                found.at("rollupHours", "Rollup policies require a frequency");
            }
        },
        "310dc3bfdc" => |value, _, found| {
            if truthy(value, "botId") && truthy(value, "groupId") {
                found.at("botId", "Provide at most one of botId or groupId");
            }
        },
        "4192a267f0" => routines::known_event_fields,
        "4b23a778e2" => shapes::import_files,
        "5b88f41e26" => connections::server_url,
        "6a563ce1b2" => |value, _, found| {
            if !either(value, "botId", "groupId") {
                found.at("botId", "Provide exactly one of botId or groupId");
            }
        },
        "6bab76f97e" => shapes::import_agents,
        "7340cf117b" => |value, _, found| {
            if shapes::size(value) > 8 {
                found.say("At most 8 credential files are allowed", Vec::new());
            }
        },
        "7396015b85" => connections::site_required,
        "7d6ee7529e" => connections::model_settings,
        "8956e5743e" => routines::distinct_subscriptions,
        "8b15aab8db" => shapes::chart_rows,
        "8f95850552" => chat::point_sources,
        "94c13c8be2" => routines::known_filter_fields,
        "9a01125e8b" => chat::thinking_activity,
        "b021cd614b" => routines::keeps_a_trigger,
        "bb3a26c131" => |value, _, found| {
            if shapes::size(value) > 32 {
                found.say("At most 32 headers are allowed", Vec::new());
            }
        },
        "c1964229ed" => connections::secret_destination,
        "c2410f05e4" => shapes::import_file_size,
        "c26789f780" => routines::watch,
        "c9f5019ebe" => routines::model_change,
        "cd6f421d46" => routines::routine,
        "f674066fb3" => |value, _, found| {
            let given = |key| !trimmed(value.at(key)).is_empty();
            if !given("content") && !(given("name") && given("description")) {
                let message = "Provide content (SKILL.md) or name + description (+ optional body)";
                found.at("content", message);
            }
        },
        "f6eb9a897e" => |value, _, found| {
            let edits = any_set(value, &["content", "name", "description", "body"]);
            if truthy(value, "file") && edits {
                let message = "Update the skill file separately from the skill document.";
                found.at("file", message);
            }
            if !truthy(value, "file") && !edits {
                found.at("content", "Provide at least one field to update");
            }
        },
        "fb6627759c" => |value, _, found| {
            if shapes::size(value) > 32 {
                found.say("At most 32 environment variables are allowed", Vec::new());
            }
        },
        _ => return None,
    })
}

fn truthy(value: &Value, key: &str) -> bool {
    value.at(key).is_truthy()
}

fn is_null(value: &Value, key: &str) -> bool {
    *value.at(key) == Value::Null
}

/// `value?.trim()`, with nothing for anything but text.
fn trimmed(value: &Value) -> &str {
    rakazo_core::js::trim(value.as_str().unwrap_or_default())
}

fn starts_with(value: &Value, prefix: &str) -> bool {
    value.as_str().is_some_and(|text| text.starts_with(prefix))
}

/// Exactly one of two properties.
fn either(value: &Value, one: &str, other: &str) -> bool {
    truthy(value, one) != truthy(value, other)
}

fn any_set(value: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|key| !value.at(key).is_undefined())
}

fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

/// Whether no two items give the same text.
fn unique(value: &Value, name: impl Fn(&Value) -> String) -> bool {
    let mut seen = std::collections::HashSet::new();
    items(value).iter().all(|item| seen.insert(name(item)))
}
