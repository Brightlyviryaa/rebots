//! What a member's bots may do without asking. Mirrors `approvalRules` in
//! `apps/api/src/routes/account.ts`.

use rakazo_contract::value::{Object, Value};

use super::{given, ok};
use crate::approvals::{self, Expected, Rule, Wanted};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::overrides::Holder;

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "approvalRules/effective" => effective,
    "approvalRules/list" => list,
    "approvalRules/set" => set,
    "approvalRules/remove" => remove,
];

fn holder(value: &Value) -> Option<Holder> {
    value.at("scope").as_str().and_then(Holder::named)
}

fn wanted(input: &Value) -> Wanted<'_> {
    let seen = input.at("expectedTarget");
    let expected = Expected {
        space_id: given(seen, "spaceId"),
        holder: holder(seen),
    };
    Wanted {
        holder: holder(input),
        expected: (!seen.is_undefined()).then_some(expected),
    }
}

fn shown(rule: Rule) -> Value {
    let shown: Object = [
        ("id", rule.id),
        ("effect", rule.effect),
        ("matchKind", rule.kind),
        ("matchValue", rule.value),
        ("createdAt", rule.created_at.iso()),
    ]
    .into_iter()
    .collect();
    shown.into()
}

fn all(rules: Vec<Rule>) -> Value {
    rules.into_iter().map(shown).collect::<Vec<_>>().into()
}

fn changed(call: &Call) {
    let scope = format!("preferences:{}", call.actor.user_id);
    call.services.signals.space_changed(&scope, "preferences");
}

async fn effective(call: Call, _: Value) -> Result<Value, Error> {
    let (holder, rules, review) = approvals::effective(&call.db, &call.actor).await?;
    let target: Object = [
        ("scope", holder.name()),
        ("spaceId", call.actor.space_id.as_str()),
    ]
    .into_iter()
    .collect();
    let shown: Object = [
        ("target", Value::from(target)),
        ("rules", all(rules)),
        ("mode", review.mode().into()),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let rules = approvals::rules(&call.db, &call.actor, holder(&input)).await?;
    Ok(all(rules))
}

async fn set(call: Call, input: Value) -> Result<Value, Error> {
    let rule = (
        given(&input, "effect"),
        given(&input, "matchKind"),
        given(&input, "matchValue"),
    );
    let contract = &call.services.contract;
    let saved = approvals::save(&call.db, contract, &call.actor, rule, wanted(&input)).await?;
    changed(&call);
    Ok(shown(saved))
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    approvals::remove(&call.db, &call.actor, given(&input, "id"), wanted(&input)).await?;
    changed(&call);
    Ok(ok())
}
