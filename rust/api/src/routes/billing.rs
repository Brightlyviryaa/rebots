//! What a server where nobody pays answers about payments; `Rpc::is_ported` leaves the others to
//! the TypeScript API. Mirrors the billing parts of `apps/api/src/routes/account.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};

use crate::auth::admins::require_admin;
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 25] = procedures![
    "accessGrants/codes" => no_credits,
    "accessGrants/create" => no_credits,
    "accessGrants/list" => no_credits,
    "accessGrants/revoke" => no_credits,
    "billing/abandonStorePurchase" => no_billing,
    "billing/accountDeletion" => account_deletion,
    "billing/changeTier" => no_billing,
    "billing/checkout" => no_billing,
    "billing/claimReferral" => no_billing,
    "billing/computerUsage" => no_billing,
    "billing/endTrial" => no_billing,
    "billing/portal" => no_billing,
    "billing/purchaseCredits" => no_billing,
    "billing/redeemCreditCode" => no_billing,
    "billing/refresh" => no_billing,
    "billing/renewTrial" => no_billing,
    "billing/selectFunding" => no_billing,
    "billing/setMonthlyCredits" => no_billing,
    "billing/startStorePurchase" => no_billing,
    "billing/status" => no_billing,
    "billing/switchToYearly" => no_billing,
    "billing/verifyStorePurchase" => no_billing,
    "cloudComputers/size/get" => no_size,
    "cloudComputers/size/set" => no_billing,
    "feedback/submit" => no_feedback,
];

async fn no_billing(_: Call, _: Value) -> Result<Value, Error> {
    Err(Refused::new("NOT_FOUND", 404, "Billing is not enabled").into())
}

async fn no_credits(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    Err(Refused::new("NOT_FOUND", 404, "Model credits are not enabled").into())
}

async fn no_size(_: Call, _: Value) -> Result<Value, Error> {
    Ok(Value::Null)
}

async fn no_feedback(_: Call, _: Value) -> Result<Value, Error> {
    let message = "In-app feedback is only available on hosted deployments.";
    Err(ClientError::new(Kind::Forbidden, message).into())
}

async fn account_deletion(_: Call, _: Value) -> Result<Value, Error> {
    let deletion: Object = [("storeCancelRequired", false)].into_iter().collect();
    Ok(deletion.into())
}
