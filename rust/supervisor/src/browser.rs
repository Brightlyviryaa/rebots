//! Commands for the page browser helper in a computer. Only known fields are passed on.

use serde_json::{Map, Value};

use crate::actions::MAX_ACTIONS;
use crate::check::{Checked, Invalid, Object, require, url};

const MAX_LISTED: usize = usize::MAX;

/// A checked command, holding only the fields the helper knows.
pub struct Request {
    pub command: &'static str,
    pub body: Value,
    /// Whether it carries saved logins or cards, which must not reach a command line: any process
    /// in the computer can read those, the bot's own shell included.
    pub carries_secret: bool,
}

/// Copies fields that pass their check.
struct Picked<'v> {
    from: Object<'v>,
    kept: Map<String, Value>,
}

impl<'v> Picked<'v> {
    fn of(value: &'v Value) -> Checked<Self> {
        Ok(Self {
            from: Object::of(value)?,
            kept: Map::new(),
        })
    }

    fn keep(&mut self, name: &str, value: impl Into<Value>) {
        self.kept.insert(name.to_owned(), value.into());
    }

    fn copy(&mut self, name: &str) {
        if let Some(value) = self.from.maybe(name) {
            self.keep(name, value.clone());
        }
    }

    fn maybe_text(&mut self, name: &str, least: usize, most: usize) -> Checked<Option<&'v str>> {
        let text = self.from.maybe_sized(name, least, most)?;
        self.copy(name);
        Ok(text)
    }

    fn text(&mut self, name: &str, least: usize, most: usize) -> Checked<&'v str> {
        self.maybe_text(name, least, most)?.ok_or(Invalid)
    }

    fn maybe_choice(&mut self, name: &str, choices: &[&str]) -> Checked<Option<&'v str>> {
        let choice = self.from.maybe_one_of(name, choices)?;
        self.copy(name);
        Ok(choice)
    }

    fn maybe_flag(&mut self, name: &str) -> Checked<()> {
        self.from.maybe_flag(name)?;
        self.copy(name);
        Ok(())
    }

    fn maybe_url(&mut self, name: &str, most: usize) -> Checked<Option<url::Url>> {
        let Some(text) = self.from.maybe_text(name)? else {
            return Ok(None);
        };
        let (text, url) = url(text)?;
        require(rakazo_core::js::length(&text) <= most)?;
        self.keep(name, text);
        Ok(Some(url))
    }

    fn url(&mut self, name: &str, most: usize) -> Checked<url::Url> {
        self.maybe_url(name, most)?.ok_or(Invalid)
    }

    /// Items of a list, each checked on its own.
    fn maybe_each(
        &mut self,
        name: &str,
        most: usize,
        check: impl Fn(&Value) -> Checked<Value>,
    ) -> Checked<Option<usize>> {
        let Some(items) = self.from.maybe_list(name, most)? else {
            return Ok(None);
        };
        let items: Vec<Value> = items.iter().map(check).collect::<Checked<_>>()?;
        let count = items.len();
        self.keep(name, items);
        Ok(Some(count))
    }

    fn each(
        &mut self,
        name: &str,
        most: usize,
        check: impl Fn(&Value) -> Checked<Value>,
    ) -> Checked<usize> {
        self.maybe_each(name, most, check)?.ok_or(Invalid)
    }

    fn done(self) -> Checked<Value> {
        Ok(Value::Object(self.kept))
    }
}

fn sized_text(least: usize, most: usize) -> impl Fn(&Value) -> Checked<Value> {
    move |value| {
        let text = value.as_str().ok_or(Invalid)?;
        require((least..=most).contains(&rakazo_core::js::length(text)))?;
        Ok(value.clone())
    }
}

fn anything(value: &Value) -> Checked<Value> {
    Ok(value.clone())
}

fn site(value: &Value) -> Checked<Value> {
    let mut site = Picked::of(value)?;
    site.text("siteKey", 1, 260)?;
    site.url("origin", 2048)?;
    site.each("cookies", 500, anything)?;
    site.each("localStorage", 1000, anything)?;
    site.each("indexedDB", 32, anything)?;
    site.maybe_flag("storageComplete")?;
    site.done()
}

fn point(value: &Value) -> Checked<Value> {
    let mut point = Picked::of(value)?;
    for axis in ["x", "y"] {
        point.from.number(axis)?;
        point.copy(axis);
    }
    point.done()
}

fn checked_click(value: &Value) -> Checked<Value> {
    let mut step = Picked::of(value)?;
    step.text("kind", 0, 40)?;
    step.maybe_text("ref", 0, 200)?;
    step.done()
}

fn fill(step: &mut Picked, kind: &str) -> Checked<()> {
    let has_ref = step.maybe_text("ref", 1, 200)?.is_some();
    step.text("text", 0, 32_000)?;
    let has_origin = step.maybe_url("origin", 2048)?.is_some();
    let field = step.maybe_choice("field", &["username", "password", "card", "code"])?;
    let card_field = step.maybe_choice("cardField", &["number", "expiry", "cvc", "postal_code"])?;
    // The field decides which inputs the helper accepts for a saved login or card.
    require(!has_origin || field.is_some())?;
    // A card detail is hidden and checked only when bound to the merchant's origin.
    require(field != Some("card") || has_origin)?;
    // A one-time code goes into one field of the site that asked for it.
    require(field != Some("code") || (kind == "fill" && has_ref && has_origin))?;
    require(match card_field {
        Some(_) => kind == "fill" && field == Some("card") && !has_ref,
        None => has_ref,
    })
}

fn act_step(value: &Value) -> Checked<Value> {
    let mut step = Picked::of(value)?;
    let kind = step.text("kind", 0, MAX_LISTED)?;
    match kind {
        "click" => {
            step.text("ref", 1, 200)?;
            // The user approved a purchase click on this site.
            step.maybe_flag("approved")?;
            // Empty for a page without a host.
            step.maybe_text("site", 0, 253)?;
            step.maybe_text("label", 0, 200)?;
            step.maybe_text("amount", 0, 100)?;
        }
        "upload" => {
            step.text("ref", 1, 200)?;
            require(step.each("paths", 10, sized_text(1, 1024))? > 0)?;
            step.maybe_each("roots", 2, sized_text(1, 1024))?;
        }
        "pay_token" => {
            step.text("text", 1, 4096)?;
            step.url("origin", 2048)?;
            step.text("merchantAccountId", 1, 128)?;
        }
        "fill" | "type" => fill(&mut step, kind)?,
        _ => return Err(Invalid),
    }
    step.done()
}

impl Request {
    pub fn parse(value: &Value) -> Checked<Self> {
        let mut body = Picked::of(value)?;
        let command = match body.text("command", 0, MAX_LISTED)? {
            "navigate" => {
                let url = body.url("url", 8192)?;
                require(matches!(url.scheme(), "http" | "https"))?;
                require(url.username().is_empty() && url.password().is_none_or(str::is_empty))?;
                body.maybe_text("downloads", 1, 1024)?;
                "navigate"
            }
            "snapshot" => {
                body.maybe_text("query", 0, 200)?;
                body.maybe_text("downloads", 1, 1024)?;
                "snapshot"
            }
            "purchase_check" => {
                body.maybe_each("actions", MAX_ACTIONS, checked_click)?;
                for flag in ["desktop", "enter", "unplaced"] {
                    body.maybe_flag(flag)?;
                }
                body.maybe_each("points", MAX_ACTIONS, point)?;
                "purchase_check"
            }
            "hydrate_session" => {
                body.text("connectionId", 1, 128)?;
                let revision = body.from.maybe_integer("revision")?.ok_or(Invalid)?;
                require(revision >= 0)?;
                body.keep("revision", revision);
                for flag in ["force", "commitMarker", "clearAll"] {
                    body.maybe_flag(flag)?;
                }
                body.maybe_each("keepOrigins", 250, |origin| {
                    let (origin, _) = url(origin.as_str().ok_or(Invalid)?)?;
                    require(rakazo_core::js::length(&origin) <= 2048)?;
                    Ok(origin.into())
                })?;
                body.each("sites", 250, site)?;
                "hydrate_session"
            }
            "act" => {
                body.maybe_text("downloads", 1, 1024)?;
                require(body.each("actions", MAX_ACTIONS, act_step)? > 0)?;
                "act"
            }
            _ => return Err(Invalid),
        };
        let body = body.done()?;
        let steps = body.get("actions").and_then(Value::as_array);
        let bound = |step: &Value| step.get("origin").is_some();
        let carries_secret = command == "hydrate_session"
            || (command == "act" && steps.is_some_and(|steps| steps.iter().any(bound)));
        Ok(Self {
            command,
            body,
            carries_secret,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn act(step: Value) -> Checked<Request> {
        Request::parse(&json!({ "command": "act", "actions": [step] }))
    }

    #[test]
    fn keeps_known_fields_only() {
        let request = act(json!({ "kind": "click", "ref": "e1", "extra": "x" })).unwrap();
        assert_eq!(
            request.body.to_string(),
            r#"{"command":"act","actions":[{"kind":"click","ref":"e1"}]}"#
        );
        assert!(!request.carries_secret);
        let navigate = json!({ "command": "navigate", "url": " https://a.example/\n " });
        let request = Request::parse(&navigate).unwrap();
        assert_eq!(request.body["url"], "https://a.example/");
        for url in [
            "file:///etc",
            "https://u@a.example",
            "https://:p@a.example",
            "a.example",
        ] {
            let navigate = json!({ "command": "navigate", "url": url });
            assert!(Request::parse(&navigate).is_err(), "{url}");
        }
    }

    #[test]
    fn a_saved_login_needs_its_site_and_field() {
        let fill = |extra: Value| {
            let mut step = json!({ "kind": "fill", "text": "fixture" });
            let fields = step.as_object_mut().unwrap();
            fields.extend(extra.as_object().unwrap().clone());
            act(step)
        };
        let origin = "https://a.example";
        let secret = fill(json!({ "ref": "e", "origin": origin, "field": "password" }));
        assert!(secret.unwrap().carries_secret);
        assert!(fill(json!({ "origin": origin, "field": "card", "cardField": "cvc" })).is_ok());
        for refused in [
            json!({}),
            json!({ "ref": "e", "origin": origin }),
            json!({ "ref": "e", "field": "card" }),
            json!({ "ref": "e", "field": "code" }),
            json!({ "ref": "e", "origin": origin, "field": "card", "cardField": "cvc" }),
            json!({ "ref": null }),
        ] {
            assert!(fill(refused.clone()).is_err(), "{refused}");
        }
        assert!(Request::parse(&json!({ "command": "act", "actions": [] })).is_err());
        let hydrate = json!({ "command": "hydrate_session", "connectionId": "c", "revision": 0, "sites": [] });
        assert!(Request::parse(&hydrate).unwrap().carries_secret);
    }
}
