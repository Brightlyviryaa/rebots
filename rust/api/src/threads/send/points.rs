//! Things a person picked on their screen for a message. Mirrors
//! `packages/core/src/messages/point-sources.ts` and `point-sources.prompt.ts` beside it.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{json_text, length, one_line, prefix, trim, trim_end};
use rakazo_core::messages::credentials::looks_like_one;
use rakazo_db::text::strip_directional_controls;
use url::Url;

use crate::rpc::error::Error;

const ADDRESS: usize = 2_048;

fn refused() -> Error {
    let message = "A picked item looks like it holds a password or key, so nothing was sent. Remove it and try again.";
    let refused = ClientError::new(Kind::BadRequest, message);
    refused.with_code("POINT_SOURCE_REFUSED").into()
}

/// The text without what does not show, or nothing when none is left.
fn clean(source: &Value, name: &str, most: usize, is_line: bool) -> Result<Option<String>, Error> {
    let Some(text) = source.at(name).as_str().filter(|text| !text.is_empty()) else {
        return Ok(None);
    };
    let shows = |character: char| match character {
        '\n' | '\t' => character,
        _ if character.is_control() => ' ',
        _ => character,
    };
    let text: String = strip_directional_controls(text)
        .chars()
        .map(shows)
        .collect();
    let text = match is_line {
        true => one_line(&text),
        false => spaced(&text),
    };
    if looks_like_one(&text) {
        return Err(refused());
    }
    let text = trim(prefix(trim(&text), most));
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// Lines without space at their ends, and no more than one empty line between two.
fn spaced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut breaks = 0;
    for (index, line) in text.split('\n').map(trim_end).enumerate() {
        breaks += usize::from(index > 0);
        if !line.is_empty() {
            out.extend(std::iter::repeat_n('\n', breaks.min(2)));
            out.push_str(line);
            breaks = 0;
        }
    }
    out
}

/// The address of a page without what may be private in it.
fn address(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    let is_open = url.username().is_empty() && url.password().is_none_or(str::is_empty);
    if url.scheme() != "https" || !is_open {
        return None;
    }
    let address = format!("{}{}", url.origin().ascii_serialization(), url.path());
    (length(&address) <= ADDRESS).then_some(address)
}

/// The blocks a message keeps of what was picked.
pub fn blocks(sources: &[Value]) -> Result<Vec<Value>, Error> {
    let block = |source: &Value| {
        let role = source.at("role").as_str().unwrap_or_default();
        let app = clean(source, "app", 80, true)?;
        let label = clean(source, "label", 160, true)?;
        let text = clean(source, "text", 4_000, false)?;
        let context = clean(source, "context", 2_000, false)?;
        let title = clean(source, "pageTitle", 200, true)?;
        let given = source.at("pageUrl").as_str().unwrap_or_default();
        let page = address(given);
        let window = clean(source, "windowTitle", 200, true)?;
        let image = source.at("imageArtifactId").as_str();
        if looks_like_one(given) || page.as_deref().is_some_and(looks_like_one) {
            return Err(refused());
        }
        let mut block = Object::from_iter([
            ("kind", Value::from("point_source")),
            ("app", app.unwrap_or_else(|| "App".to_owned()).into()),
            ("role", role.into()),
            ("label", label.unwrap_or_else(|| role.to_owned()).into()),
        ]);
        let further = [
            ("text", text),
            ("context", context),
            ("windowTitle", window),
            ("pageTitle", title),
            ("pageUrl", page),
            ("imageArtifactId", image.map(str::to_owned)),
        ];
        for (name, value) in further {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                block.insert(name, value);
            }
        }
        Ok(block.into())
    };
    sources.iter().map(block).collect()
}

/// The picture of a picked item.
pub fn image(block: &Value) -> Option<&str> {
    block.at("imageArtifactId").as_str()
}

/// How a bot is told of a picked item. What the item says cannot end the frame around it.
pub fn note(block: &Value) -> String {
    let fields = block.as_object().map(Object::iter).into_iter().flatten();
    let fields = fields.filter_map(|(name, value)| match name {
        "kind" | "imageArtifactId" => None,
        _ => Some((name, value.as_str()?)),
    });
    let image = image(block).map(|_| ("image", "attached"));
    let fields = fields.chain(image);
    let fields = fields.map(|(name, value)| format!("{}:{}", json_text(&name), json_text(&value)));
    let source = fields.collect::<Vec<_>>().join(",");
    let source = source.replace('<', "\\u003c").replace('>', "\\u003e");
    format!("<screen_source>{{{source}}}</screen_source>")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_one_gap() {
        for (text, wanted) in [
            ("a  \n\n\n\nb\n c", "a\n\nb\n c"),
            ("\n\n\na", "\n\na"),
            ("a\nb\n\n\n", "a\nb"),
        ] {
            assert_eq!(trim(&spaced(text)), trim(wanted), "{text:?}");
        }
    }

    #[test]
    fn an_address_loses_what_is_private() {
        let shown = address("https://example.com/a?token=1#b");
        assert_eq!(shown.as_deref(), Some("https://example.com/a"));
        assert_eq!(address("https://ann:word@example.com/a"), None);
        assert_eq!(address("http://example.com/a"), None);
    }
}
