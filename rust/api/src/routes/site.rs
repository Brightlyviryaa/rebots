//! Answers that only depend on the deployment. Mirrors parts of `apps/api/src/routes/content.ts`
//! and `onboarding.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;

use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "export/accountPage" => account_page,
    "integrationSetup/get" => integration_setup,
    "integrationSetup/save" => save_integration,
];

/// A page of the web app.
fn page(call: &Call, path: &str) -> Result<Value, Error> {
    let url = call.services.site.web_origin.join(path);
    let url = url.map_err(|error| Failure::new(error.to_string()))?;
    Ok(url.to_string().into())
}

async fn account_page(call: Call, _: Value) -> Result<Value, Error> {
    let pages: Object = [
        ("url", page(&call, "/account-data/export")?),
        ("importUrl", page(&call, "/account-data/import")?),
    ]
    .into_iter()
    .collect();
    Ok(pages.into())
}

async fn integration_setup(call: Call, _: Value) -> Result<Value, Error> {
    let setup: Object = [
        ("canConfigure", false.into()),
        ("needsSetup", false.into()),
        ("webUrl", page(&call, "/integrations/setup")?),
        ("providers", Value::Array(Vec::new())),
    ]
    .into_iter()
    .collect();
    Ok(setup.into())
}

async fn save_integration(_: Call, _: Value) -> Result<Value, Error> {
    Err(Refused::new("FORBIDDEN", 403, "Forbidden").into())
}
