//! The most a person's bots may spend. Mirrors `apps/api/src/routes/spending-limit.ts` and the
//! reading half of `packages/db/src/billing/spending.ts`.

use std::collections::HashMap;

use jiff::civil::{Date, Weekday};
use rakazo_contract::value::{Object, Value};
use rakazo_core::zones::Zone;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Timestamp;

use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "spendingLimit/get" => get,
    "spendingLimit/set" => set,
    "spendingLimit/payments" => payments,
];

const CURRENCIES: [&str; 4] = ["usd", "eur", "gbp", "ils"];
/// The most a limit can be set to, in minor units.
const MAX_LIMIT: i32 = 100_000_000;
const RECENT: i32 = 50;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Period {
    Day,
    Week,
    Month,
    /// Counts from when the limit was set.
    None,
}

impl Period {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "day" => Some(Self::Day),
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
            Self::None => "none",
        }
    }

    /// When spending last started again from zero: midnight in the person's time zone, of today,
    /// of Monday or of the month's first day.
    fn start(self, starts_at: Timestamp, timezone: &str, now: Timestamp) -> Timestamp {
        let zone = Zone::or_utc(timezone);
        let today = zone.local(now.0).date();
        let back = |date: Date| {
            let days = date.weekday().since(Weekday::Monday);
            date.checked_sub(jiff::Span::new().days(days))
                .unwrap_or(date)
        };
        let first = match self {
            Self::None => return starts_at,
            Self::Day => today,
            Self::Week => back(today),
            Self::Month => today.first_of_month(),
        };
        Timestamp(zone.instant(first.at(0, 0, 0, 0)))
    }
}

struct Limit {
    amount: i32,
    currency: &'static str,
    period: Period,
    starts_at: Timestamp,
}

impl Limit {
    async fn load(call: &Call) -> Result<Option<Self>, Error> {
        let sql = r#"SELECT "amount", "currency", "period", "startsAt" FROM "spending_limits" WHERE "userId" = $1"#;
        let Some(row) = call.db.first(sql, &[&call.actor.user_id]).await? else {
            return Ok(None);
        };
        let amount: i32 = row.try_get(0)?;
        let currency: String = row.try_get(1)?;
        let currency = CURRENCIES.into_iter().find(|known| *known == currency);
        let period = Period::parse(&row.try_get::<_, String>(2)?);
        // A stored limit this release cannot read still limits: each part it cannot read becomes
        // the strictest valid one, and it stays in Settings for the person to fix.
        if !(1..=MAX_LIMIT).contains(&amount) || currency.is_none() || period.is_none() {
            let message = "stored spending limit is invalid; enforcing the strictest reading";
            call.services.log.warn(message, &[]);
        }
        Ok(Some(Self {
            amount: amount.clamp(1, MAX_LIMIT),
            currency: currency.unwrap_or("usd"),
            period: period.unwrap_or(Period::None),
            starts_at: row.try_get(3)?,
        }))
    }

    async fn spent(&self, call: &Call) -> Result<i64, Error> {
        let user_id = &call.actor.user_id;
        let sql = r#"SELECT "timezone" FROM "user" WHERE "id" = $1"#;
        let zone: Option<String> = match call.db.first(sql, &[user_id]).await? {
            Some(row) => row.try_get(0)?,
            None => None,
        };
        let zone = zone.unwrap_or_default();
        let since = self.period.start(self.starts_at, &zone, Timestamp::now());
        let sql = r#"SELECT coalesce(sum("amount"), 0)::int8 FROM "payments"
            WHERE "userId" = $1 AND "currency" = $2 AND "releasedAt" IS NULL AND "createdAt" >= $3"#;
        let sum = call
            .db
            .first(sql, &[user_id, &self.currency, &since])
            .await?;
        Ok(match sum {
            Some(row) => row.try_get(0)?,
            None => 0,
        })
    }

    fn shown(&self) -> Value {
        let shown: Object = [
            ("amount", Value::from(self.amount)),
            ("currency", self.currency.into()),
            ("period", self.period.name().into()),
        ]
        .into_iter()
        .collect();
        shown.into()
    }
}

/// The limit matters once a bot has a way to pay, a saved card or a connected wallet, or has paid.
async fn can_pay(call: &Call) -> Result<bool, Error> {
    let sql = r#"SELECT EXISTS (SELECT 1 FROM "vault_credentials" WHERE "userId" = $1 AND "auth"->>'type' = 'card')
        OR EXISTS (SELECT 1 FROM "payment_wallets" WHERE "userId" = $1 AND "status" = 'connected')
        OR EXISTS (SELECT 1 FROM "payments" WHERE "userId" = $1 AND "releasedAt" IS NULL)"#;
    Ok(match call.db.first(sql, &[&call.actor.user_id]).await? {
        Some(row) => row.try_get(0)?,
        None => false,
    })
}

async fn status(call: &Call) -> Result<Value, Error> {
    let limit = Limit::load(call).await?;
    let (spent, shown) = match &limit {
        Some(limit) => (limit.spent(call).await?, true),
        None => (0, can_pay(call).await?),
    };
    let status: Object = [
        ("limit", limit.map_or(Value::Null, |limit| limit.shown())),
        ("spent", spent.into()),
        ("shown", shown.into()),
    ]
    .into_iter()
    .collect();
    Ok(status.into())
}

async fn get(call: Call, _: Value) -> Result<Value, Error> {
    status(&call).await
}

/// Changing the amount keeps what was spent; a limit that never resets starts counting again when
/// it is set, or switched to from one that resets.
async fn set(call: Call, input: Value) -> Result<Value, Error> {
    let user_id = &call.actor.user_id;
    let limit = input.at("limit");
    let tx = call.db.begin(Options::default()).await?;
    // Under the payments' lock, so a payment checked against the old limit is recorded before the
    // new one is saved, and every later payment sees the new one.
    let lock = format!("spending:{user_id}");
    let sql = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))::text";
    tx.rows(sql, &[&lock]).await?;
    if limit.is_nullish() {
        let sql = r#"DELETE FROM "spending_limits" WHERE "userId" = $1"#;
        tx.execute(sql, &[user_id]).await?;
    } else {
        #[allow(clippy::cast_possible_truncation)]
        let amount = limit.at("amount").as_number().unwrap_or_default() as i32;
        let sql = r#"INSERT INTO "spending_limits" AS stored ("userId", "amount", "currency", "period", "startsAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $5)
            ON CONFLICT ("userId") DO UPDATE SET "amount" = EXCLUDED."amount", "currency" = EXCLUDED."currency",
                "period" = EXCLUDED."period", "updatedAt" = EXCLUDED."updatedAt",
                "startsAt" = CASE WHEN EXCLUDED."period" = 'none' AND stored."period" <> 'none'
                    THEN EXCLUDED."startsAt" ELSE stored."startsAt" END"#;
        let currency = limit.at("currency").as_str().unwrap_or_default();
        let period = limit.at("period").as_str().unwrap_or_default();
        tx.execute(
            sql,
            &[user_id, &amount, &currency, &period, &Timestamp::now()],
        )
        .await?;
    }
    tx.commit().await?;
    status(&call).await
}

/// The latest payments that count, newest first, each with its bot's name while the bot is in a
/// Space the person belongs to. Payments are the person's across Spaces, so names are too.
async fn payments(call: Call, _: Value) -> Result<Value, Error> {
    let user_id = &call.actor.user_id;
    let sql = r#"SELECT "id", "site", "amount", "currency", "botId", "createdAt" FROM "payments"
        WHERE "userId" = $1 AND "releasedAt" IS NULL ORDER BY "createdAt" DESC, "id" DESC LIMIT $2::int4"#;
    let rows = call.db.rows(sql, &[user_id, &RECENT]).await?;
    let bots = rows.iter().map(|row| row.try_get(4));
    let bots = bots.collect::<Result<Vec<String>, _>>()?;
    let system = call
        .services
        .db
        .system("payment bot names in the user's Spaces");
    let sql = r#"SELECT bot."id", bot."name" FROM "bots" AS bot WHERE bot."id" = ANY($1)
        AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = bot."spaceId" AND "userId" = $2)"#;
    let named = system.rows(sql, &[&bots, user_id]).await?;
    let named = named
        .iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
    let names: HashMap<String, String> = named.collect::<Result<_, Error>>()?;
    let mut shown = Vec::with_capacity(rows.len());
    for (row, bot) in rows.iter().zip(&bots) {
        let payment: Object = [
            ("id", Value::from(row.try_get::<_, String>(0)?)),
            ("site", row.try_get::<_, String>(1)?.into()),
            ("amount", row.try_get::<_, i32>(2)?.into()),
            ("currency", row.try_get::<_, String>(3)?.into()),
            ("botName", names.get(bot).cloned().into()),
            ("createdAt", row.try_get::<_, Timestamp>(5)?.iso().into()),
        ]
        .into_iter()
        .collect();
        shown.push(payment);
    }
    Ok(shown.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        Timestamp(text.parse::<jiff::Timestamp>().unwrap().as_millisecond())
    }

    #[test]
    fn a_period_starts_at_midnight_where_the_person_is() {
        let now = at("2026-03-29T22:30:00Z");
        let start =
            |period: Period, zone| period.start(at("2020-01-01T00:00:00Z"), zone, now).iso();
        assert_eq!(
            start(Period::Day, "Asia/Jakarta"),
            "2026-03-29T17:00:00.000Z"
        );
        assert_eq!(start(Period::Day, ""), "2026-03-29T00:00:00.000Z");
        // Sunday belongs to the week that began the Monday before; the clocks changed in between.
        assert_eq!(start(Period::Week, "UTC"), "2026-03-23T00:00:00.000Z");
        assert_eq!(
            start(Period::Month, "Europe/London"),
            "2026-03-01T00:00:00.000Z"
        );
        assert_eq!(start(Period::None, "UTC"), "2020-01-01T00:00:00.000Z");
        // A midnight the clocks skip.
        let skipped = Period::Day.start(now, "Africa/Cairo", at("2026-04-24T10:00:00Z"));
        assert_eq!(skipped.iso(), "2026-04-23T22:00:00.000Z");
    }
}
