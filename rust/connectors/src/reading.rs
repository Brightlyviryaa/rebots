//! Reading what providers answer, in which anything may be missing.

use std::future::Future;

use rakazo_core::failure::Failure;
use serde_json::Value;
use url::Url;

/// A text that is not empty.
pub fn text<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    let text = value.get(name).and_then(Value::as_str);
    text.filter(|text| !text.is_empty())
}

pub fn owned(value: &Value, name: &str) -> Option<String> {
    text(value, name).map(str::to_owned)
}

pub fn is_true(value: &Value, name: &str) -> bool {
    value.get(name) == Some(&Value::Bool(true))
}

/// A list that is empty where there is none.
pub fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    let list = value.get(name).and_then(Value::as_array);
    list.map(Vec::as_slice).unwrap_or_default()
}

/// The same app in other letters is the same app.
pub fn key(slug: &str) -> String {
    rakazo_core::js::trim(slug).to_lowercase()
}

/// Reads page after page until none follows, up to a number of them.
pub async fn pages<T, F>(
    most: usize,
    mut page: impl FnMut(Option<String>) -> F,
) -> Result<Vec<T>, Failure>
where
    F: Future<Output = Result<(Vec<T>, Option<String>), Failure>>,
{
    let mut all = Vec::new();
    let mut cursor = None;
    for _ in 0..most {
        let (items, next) = page(cursor).await?;
        all.extend(items);
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    Ok(all)
}

/// The address of a page to sign in at, which has to be one that nobody can listen in on.
pub fn secure(address: Option<&str>, provider: &str) -> Result<Url, Failure> {
    let url = address.and_then(|address| Url::parse(address).ok());
    let is_secure = |url: &Url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    };
    url.filter(is_secure).ok_or_else(|| {
        let message = format!("{provider} did not return a secure HTTPS connect URL");
        Failure::new(message)
    })
}

/// What an app says whose mailbox an account is. Nothing where the account cannot be read.
pub fn identity(status: u16, address: Option<&Value>) -> Result<Option<String>, Failure> {
    match status {
        401 | 403 | 404 => Ok(None),
        200 => {
            let address = address.and_then(Value::as_str).map(key);
            Ok(address.filter(|address| !address.is_empty()))
        }
        _ => {
            let message = format!("Mailbox profile lookup returned HTTP {status}");
            Err(Failure::new(message))
        }
    }
}
