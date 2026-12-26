//! Mnemoverse, which is a hosted service only. Mirrors
//! `packages/adapters/src/providers/memory/mnemoverse`.

use futures_util::future::FutureExt;
use http::Method;
use rakazo_core::failure::Failure;
use rakazo_core::js::length;

use crate::http::{Refusal, Request, ask, keyed, within};
use crate::place::Way;
use crate::{Outside, Prepared, Service, Values, Work, required, values};

const CLOUD: &str = "https://core.mnemoverse.com/api/v1";
const LIMIT: u64 = 15;

pub struct Mnemoverse;

async fn prepare(credentials: &Values, outside: &Outside) -> Result<Prepared, Failure> {
    let key = required(credentials, "apiKey")?;
    if length(key) < 8 {
        return Err(Failure::new("apiKey must contain at least 8 characters"));
    }
    if !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        let message = "apiKey must be printable text without spaces";
        return Err(Failure::new(message));
    }
    let request = Request {
        method: Method::GET,
        url: format!("{CLOUD}/memory/stats"),
        headers: keyed("x-api-key", key)?,
        body: None,
        reads: Some("Mnemoverse"),
    };
    let asked = ask(outside, Way::Plain, request, within(LIMIT)).await;
    asked.map_err(|refusal| {
        Failure::new(match refusal {
            Refusal::Status(status @ (401 | 403)) => {
                format!("Mnemoverse rejected the API key: {status}")
            }
            refusal => format!("Mnemoverse connection check failed: {}", refusal.said()),
        })
    })?;
    Ok(Prepared {
        settings: Values::new(),
        credentials: values([("apiKey", Some(key))]),
    })
}

impl Service for Mnemoverse {
    fn label(&self, _: &Values) -> String {
        "Mnemoverse".into()
    }

    fn target(&self, _: &Values) -> Result<String, Failure> {
        Ok(CLOUD.into())
    }

    fn needs_operator(&self, _: &Values) -> bool {
        false
    }

    fn prepare<'a>(
        &'a self,
        _: &'a Values,
        credentials: &'a Values,
        outside: &'a Outside,
    ) -> Work<'a, Prepared> {
        prepare(credentials, outside).boxed()
    }
}
