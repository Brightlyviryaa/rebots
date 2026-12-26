//! Makes the groups of an export again. Mirrors `apps/api/src/bots/agent-import-groups.ts`.

use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;

use super::told;
use crate::roster::groups::{Which, create, list};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

const FEWEST: usize = 2;
const MOST: usize = 10;

fn refusal(reason: &str, message: &str) -> Value {
    let data = Object::from_iter([("reason", Value::from(reason))]);
    Object::from_iter([("error", Value::from(message)), ("data", data.into())]).into()
}

fn is_same(group: &Value, name: &str, bots: &IndexSet<&str>) -> bool {
    let called = |name: &str| trim(name).to_lowercase();
    let members = group.at("members").as_array().unwrap_or_default();
    called(given(group, "name")) == called(name)
        && members.len() == bots.len()
        && members.iter().all(|one| bots.contains(given(one, "botId")))
}

/// Makes each group in turn, unless there is one of that name with those bots. One that is refused
/// does not stop the rest.
pub async fn restore(call: &Call, input: &Value) -> Result<Value, Error> {
    let mut known = list(call, Which::Active).await?;
    let asked = input.at("groups").as_array().unwrap_or_default();
    let mut made = Vec::with_capacity(asked.len());
    for group in asked {
        let name = given(group, "name");
        let bots = group.at("botIds").as_array().unwrap_or_default().iter();
        let bots: IndexSet<&str> = bots.filter_map(Value::as_str).collect();
        if bots.len() < FEWEST {
            let message = "A group needs at least 2 imported bots.";
            made.push(refusal("group_too_few_members", message));
            continue;
        }
        if bots.len() > MOST {
            let message = "A group can have at most 10 bots.";
            made.push(refusal("group_too_many_members", message));
            continue;
        }
        let found = known.iter().find(|one| is_same(one, name, &bots)).cloned();
        let group = match found {
            Some(group) => Ok(group),
            None => {
                let bots: Vec<String> = bots.into_iter().map(str::to_owned).collect();
                create(call, name, &bots).await
            }
        };
        made.push(match group {
            Ok(group) => {
                known.push(group.clone());
                Object::from_iter([("group", group)]).into()
            }
            Err(error) => told(error)?,
        });
    }
    Ok(made.into())
}
