//! Asks a list that anyone can search, which is not the member's nor their organization's.

use std::time::Duration;

use http::HeaderMap;
use http::header::{ACCEPT, HeaderValue};
use rakazo_contract::value::Value;
use rakazo_core::body::empty;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::fetch::{TOO_LONG, fetch};
use rakazo_core::js;
use url::Url;

use crate::models::outside::{read, request};
use crate::rpc::Call;
use crate::rpc::error::Error;

const LIMIT: Duration = Duration::from_secs(5);
const CODE: &str = "SERVICE_UNAVAILABLE";

pub struct Directory {
    /// What people know it as.
    pub name: &'static str,
    /// How much it is asked for.
    pub most: usize,
    pub most_bytes: usize,
}

impl Directory {
    fn unavailable(&self, what: &str) -> ClientError {
        ClientError::new(Kind::ServiceUnavailable, format!("{} {what}", self.name)).with_code(CODE)
    }

    pub fn invalid(&self) -> ClientError {
        self.unavailable("returned an invalid response")
    }

    /// What it finds. Its address must not point elsewhere, since the operator's own one can
    /// be in their network.
    pub async fn search(&self, call: &Call, mut url: Url, query: &str) -> Result<Value, Error> {
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("limit", &self.most.to_string());
        let failed = |failure| Error::upstream(self.unavailable("search failed"), failure);
        let json = HeaderValue::from_static("application/json");
        let request = request(
            url.as_str(),
            HeaderMap::from_iter([(ACCEPT, json)]),
            empty(),
        );
        let client = &call.services.outside.plain;
        let answer = fetch(client, request.map_err(failed)?, LIMIT, self.most_bytes).await;
        let answer = answer.map_err(failed)?;
        if answer.status.is_redirection() {
            return Err(self.unavailable("redirects are not allowed").into());
        }
        if !answer.status.is_success() {
            let status = answer.status.as_u16();
            return Err(self.unavailable(&format!("returned HTTP {status}")).into());
        }
        let body = answer.body.map_err(|failure| match failure.is(TOO_LONG) {
            true => self.unavailable("response is too large").into(),
            false => failed(failure),
        })?;
        read(&body).map_err(|failure| Error::upstream(self.invalid(), failure))
    }
}

/// A text without the space around it and no longer than this, unless nothing is left.
pub fn short(value: &Value, most: usize) -> Option<String> {
    let text = js::trim(value.as_str()?);
    (!text.is_empty()).then(|| js::prefix(text, most).to_owned())
}
