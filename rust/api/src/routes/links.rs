//! What a client shows beside a link. Mirrors `links` in `apps/api/src/routes/content.ts`.

use rakazo_contract::value::{Object, Value};

use super::given;
use crate::favicons::Answer;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 1] = procedures!["links/favicon" => favicon];

async fn favicon(call: Call, input: Value) -> Result<Value, Error> {
    let answer = call.services.favicons.of(&call, given(&input, "origin"));
    let (icon, retry) = match answer.await {
        Answer::Found(icon) => (icon, None),
        Answer::Busy => (None, Some(("retry", Value::Bool(true)))),
    };
    let icon = icon.map_or(Value::Null, |icon| Value::from(&*icon));
    Ok(Object::from_iter([("icon", icon)].into_iter().chain(retry)).into())
}
