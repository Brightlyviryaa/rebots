//! What a member's bots used of the models they pay for. Mirrors the usage part of
//! `apps/api/src/routes/content.ts` and `packages/db/src/billing/usage-breakdown.ts`.

use std::cmp::Ordering;

use jiff::ToSpan;
use jiff::civil::Date;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::zones::Zone;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use super::{moment, text};
use crate::auth::session::Actor;
use crate::models::plans;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "usage/list" => list,
    "usage/summary" => summary,
    "usage/breakdown" => breakdown,
    "usage/limits" => limits,
];

/// The member's own calls in the Space, on a model they pay for.
const OWN: &str = r#""spaceId" = $1 AND "userId" = $2 AND "fundingSource" = 'customer'"#;
/// Images and videos count no tokens, and one without a known cost leaves the cost total to the
/// others, so neither makes a total unknown.
const MEDIA: &str = r#""operationKind" IN ('image', 'video')"#;
const FIGURES: [&str; 4] = ["inputTokens", "outputTokens", "totalTokens", "costUsd"];

async fn limits(call: Call, input: Value) -> Result<Value, Error> {
    let plans = plans::of_member(&call, &input).await?;
    Ok(plans
        .into_iter()
        .map(Value::from)
        .collect::<Vec<_>>()
        .into())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    const TEXTS: [&str; 11] = [
        "id",
        "botId",
        "runId",
        "provider",
        "model",
        "costSource",
        "pricingVersion",
        "usageSource",
        "callId",
        "operationId",
        "operationKind",
    ];
    const COUNTS: [&str; 7] = [
        "inputTokens",
        "outputTokens",
        "cacheReadTokens",
        "cacheWriteTokens",
        "cacheWrite1hTokens",
        "reasoningTokens",
        "totalTokens",
    ];
    let named = |names: &[&str]| format!("\"{}\"", names.join("\", \""));
    let sql = format!(
        r#"SELECT {}, "parentRunId", "agentId", {}, "costUsd", "createdAt" FROM "usage_records"
        WHERE {OWN} ORDER BY "createdAt" DESC, "id" LIMIT 100"#,
        named(&TEXTS),
        named(&COUNTS),
    );
    let Actor { user_id, space_id } = &call.actor;
    let shown = |row: &Row| -> Result<Value, Error> {
        let mut shown = Object::new();
        let texts = TEXTS.into_iter().chain(["parentRunId", "agentId"]);
        for (index, name) in texts.enumerate() {
            shown.insert(name, text(row, index)?);
        }
        let first = TEXTS.len() + 2;
        for (index, name) in COUNTS.into_iter().enumerate() {
            shown.insert(name, row.try_get::<_, Option<i32>>(first + index)?);
        }
        let last = first + COUNTS.len();
        shown.insert("costUsd", row.try_get::<_, Option<f64>>(last)?);
        shown.insert("createdAt", moment(row, last + 1)?);
        Ok(shown.into())
    };
    let rows = call.db.rows(&sql, &[space_id, user_id]).await?;
    Ok(rows
        .iter()
        .map(shown)
        .collect::<Result<Vec<_>, _>>()?
        .into())
}

/// A figure summed over the calls that reported it, and whether all of them did.
#[derive(Clone, Copy)]
struct Figure {
    sum: Option<f64>,
    complete: bool,
}

/// Names in `partial` the figures that some calls did not report. A partial sum of zero says
/// nothing about the rest, so it is unknown. `nothing` is what a complete figure with no calls
/// behind it reads as: a group of media only has no token count.
fn known(
    shown: &mut Object,
    figures: impl IntoIterator<Item = (&'static str, Figure)>,
    nothing: Option<f64>,
) {
    let mut partial = Vec::new();
    for (name, Figure { sum, complete }) in figures {
        let some = sum.filter(|sum| *sum != 0.0);
        shown.insert(name, if complete { sum.or(nothing) } else { some });
        if !complete && some.is_some() {
            partial.push(name);
        }
    }
    if !partial.is_empty() {
        shown.insert("partial", partial);
    }
}

/// Calls added up in the database.
struct Summed {
    figures: [Figure; 4],
    calls: i64,
}

impl Summed {
    /// The sums and counts that `read` takes from a row, in its order.
    fn columns() -> String {
        let sums = FIGURES.map(|name| format!(r#"SUM("{name}")::float8, COUNT("{name}")"#));
        let sums = sums.join(", ");
        let media = format!(
            r#"COUNT(*) FILTER (WHERE {MEDIA}), COUNT(*) FILTER (WHERE {MEDIA} AND "costUsd" IS NULL)"#
        );
        format!("COUNT(*), {media}, {sums}")
    }

    fn read(row: &Row, first: usize) -> Result<Self, Error> {
        let count = |index: usize| row.try_get::<_, i64>(first + index);
        let (calls, media, unpriced) = (count(0)?, count(1)?, count(2)?);
        let mut figures = [Figure {
            sum: None,
            complete: false,
        }; 4];
        for (index, figure) in figures.iter_mut().enumerate() {
            // Only a cost is missed by media that has no price.
            let excused = if index == 3 { unpriced } else { media };
            figure.sum = row.try_get(first + 3 + index * 2)?;
            figure.complete = count(4 + index * 2)? + excused == calls;
        }
        Ok(Self { figures, calls })
    }

    fn show(&self, shown: &mut Object) {
        let nothing = (self.calls == 0).then_some(0.0);
        known(shown, FIGURES.into_iter().zip(self.figures), nothing);
        shown.insert("modelCalls", self.calls);
    }
}

async fn summary(call: Call, _: Value) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let columns = Summed::columns();
    let sql = format!(
        r#"SELECT (SELECT COUNT(DISTINCT NULLIF(COALESCE("parentRunId", "runId"), '')) FROM "usage_records" WHERE {OWN}),
            {columns} FROM "usage_records" WHERE {OWN}"#
    );
    let all = call.db.first(&sql, &[space_id, user_id]).await?;
    let all = all.ok_or_else(|| Failure::new("usage summary returned no row"))?;
    let sql = format!(
        r#"SELECT "provider", "model", {columns} FROM "usage_records" WHERE {OWN} GROUP BY 1, 2"#
    );
    let rows = call.db.rows(&sql, &[space_id, user_id]).await?;
    let models = rows.iter().map(|row| Ok((row, Summed::read(row, 2)?)));
    let mut models = models.collect::<Result<Vec<_>, Error>>()?;
    let tokens = |summed: &Summed| {
        let mut shown = Object::new();
        summed.show(&mut shown);
        let tokens = shown.get("totalTokens").and_then(Value::as_number);
        tokens.unwrap_or_default()
    };
    models.sort_by(|(_, one), (_, two)| {
        let larger = tokens(two).partial_cmp(&tokens(one));
        let larger = larger.unwrap_or(Ordering::Equal);
        larger.then_with(|| two.calls.cmp(&one.calls))
    });
    let mut shown = Object::new();
    Summed::read(&all, 1)?.show(&mut shown);
    shown.insert("runs", all.try_get::<_, i64>(0)?);
    let models = models.into_iter().map(|(row, summed)| {
        let names = [("provider", text(row, 0)?), ("model", text(row, 1)?)];
        let mut shown: Object = names.into_iter().collect();
        summed.show(&mut shown);
        Ok(shown.into())
    });
    let models = models.collect::<Result<Vec<Value>, Error>>()?;
    shown.insert("models", models);
    Ok(shown.into())
}

/// Calls folded into one row per run, day, model and bot, which every section of the answer adds
/// up. One statement reads one snapshot. A figure of a row is complete when every call it counts
/// reported it. A cache read of zero counts as measured only where the row's total is: rows from
/// before cache reads were measured hold a zero and no total.
const BREAKDOWN: &str = r#"
    WITH RECURSIVE calls AS (
      SELECT COALESCE(u."parentRunId", u."runId") AS "runId",
        width_bucket(u."createdAt", $4::timestamp(3)[]) AS day,
        u.provider, u.model, u."botId",
        COUNT(*) AS "modelCalls",
        SUM(u."inputTokens")::double precision AS "inputTokens",
        BOOL_AND(u."inputTokens" IS NOT NULL OR u.{MEDIA}) AS "inputComplete",
        SUM(u."outputTokens")::double precision AS "outputTokens",
        BOOL_AND(u."outputTokens" IS NOT NULL OR u.{MEDIA}) AS "outputComplete",
        SUM(u."totalTokens")::double precision AS "totalTokens",
        BOOL_AND(u."totalTokens" IS NOT NULL OR u.{MEDIA}) AS "totalComplete",
        SUM(u."costUsd")::double precision AS "costUsd",
        BOOL_AND(u."costUsd" IS NOT NULL OR u.{MEDIA}) AS "costComplete",
        COUNT(*) FILTER (WHERE u."costUsd" IS NULL) AS "unpricedCalls",
        SUM(u."cacheReadTokens")::double precision AS "cachedTokens",
        BOOL_AND(COALESCE(u."cacheReadTokens" > 0 OR (u."cacheReadTokens" = 0 AND u."totalTokens" IS NOT NULL), false) OR u.{MEDIA}) AS "cachedComplete"
      FROM usage_records u
      WHERE u."spaceId" = ANY($1) AND u."userId" = $2 AND u."fundingSource" = 'customer'
        AND u."createdAt" <= $3 AND ($5::timestamp IS NULL OR u."createdAt" >= $5)
      GROUP BY 1, 2, 3, 4, 5
    ), selected AS (
      SELECT * FROM calls u WHERE ($6::text IS NULL OR u.provider = $6)
        AND ($7::text IS NULL OR u.model = $7) AND ($8::text IS NULL OR u."botId" = $8)
    ), by_run AS (
      SELECT u."runId", {MEASURES} FROM selected u GROUP BY 1
    ), chain AS (
      SELECT u."runId", r."routineId", r."delegatedFromRunId", 0 AS depth
      FROM by_run u
      JOIN runs r ON r.id = u."runId" AND r."spaceId" = ANY($1) AND r."userId" = $2
      UNION ALL
      SELECT chain."runId", r."routineId", r."delegatedFromRunId", chain.depth + 1
      FROM chain
      JOIN runs r ON r.id = chain."delegatedFromRunId" AND r."spaceId" = ANY($1) AND r."userId" = $2
      WHERE chain."routineId" IS NULL AND chain.depth < 16
    )
    SELECT
      (SELECT row_to_json(t) FROM (
        SELECT {RUNS}, {MEASURES}, SUM(u."unpricedCalls")::int AS "unpricedCalls" FROM selected u
      ) t),
      (SELECT COALESCE(json_agg(t ORDER BY {LARGEST}), '[]') FROM (
        SELECT u.provider, u.model, {RUNS}, {MEASURES},
          SUM(u."cachedTokens") AS "cachedTokens", BOOL_AND(u."cachedComplete") AS "cachedComplete"
        FROM selected u GROUP BY u.provider, u.model
      ) t),
      (SELECT COALESCE(json_agg(t), '[]') FROM (
        SELECT u.day, {MEASURES} FROM selected u GROUP BY u.day
      ) t),
      -- The selectors list everything used in the range, so any bot/model pair stays selectable.
      (SELECT COALESCE(json_agg(t ORDER BY {LARGEST}), '[]') FROM (
        SELECT u."botId", COALESCE(b.name, bd.name) AS name, (b.id IS NULL) AS deleted, {RUNS}, {MEASURES}
        FROM calls u
        LEFT JOIN bots b ON b.id = u."botId"
        LEFT JOIN bot_deletions bd ON bd.id = u."botId"
        WHERE u."botId" IS NOT NULL
        GROUP BY u."botId", b.id, b.name, bd.name
      ) t),
      (SELECT COALESCE(json_agg(json_build_object('provider', t.provider, 'model', t.model) ORDER BY {LARGEST}), '[]') FROM (
        SELECT u.provider, u.model, SUM(u."totalTokens") AS "totalTokens", SUM(u."modelCalls") AS "modelCalls"
        FROM calls u GROUP BY u.provider, u.model
      ) t),
      (SELECT COALESCE(json_agg(t ORDER BY t."routineId" IS NULL, {LARGEST}, t."routineId"), '[]') FROM (
        SELECT ro.id AS "routineId", ro.name, b.name AS "botName", COUNT(u."runId")::int AS runs, {MEASURES}
        FROM by_run u
        LEFT JOIN chain c ON c."runId" = u."runId" AND c."routineId" IS NOT NULL
        LEFT JOIN routines ro ON ro.id = c."routineId" AND ro."spaceId" = ANY($1)
        LEFT JOIN bots b ON b.id = ro."botId" AND b."spaceId" = ANY($1)
        GROUP BY ro.id, ro.name, b.name
      ) t)"#;
const MEASURES: &str = r#"
    SUM(u."modelCalls")::double precision AS "modelCalls",
    SUM(u."inputTokens") AS "inputTokens",
    BOOL_AND(u."inputComplete") AS "inputComplete",
    SUM(u."outputTokens") AS "outputTokens",
    BOOL_AND(u."outputComplete") AS "outputComplete",
    SUM(u."totalTokens") AS "totalTokens",
    BOOL_AND(u."totalComplete") AS "totalComplete",
    SUM(u."costUsd") AS "costUsd",
    BOOL_AND(u."costComplete") AS "costComplete""#;

/// The figures of a row of `BREAKDOWN`, with its number of calls.
struct Measures {
    calls: f64,
    figures: [Figure; 4],
}

impl Measures {
    const NONE: Self = Self {
        calls: 0.0,
        figures: [Figure {
            sum: Some(0.0),
            complete: true,
        }; 4],
    };

    fn read(row: &Value) -> Self {
        let figure = |sum: &str, complete: &str| Figure {
            sum: row.at(sum).as_number(),
            complete: row.at(complete).is_truthy(),
        };
        Self {
            calls: row.at("modelCalls").as_number().unwrap_or_default(),
            figures: [
                figure("inputTokens", "inputComplete"),
                figure("outputTokens", "outputComplete"),
                figure("totalTokens", "totalComplete"),
                figure("costUsd", "costComplete"),
            ],
        }
    }

    fn add(&mut self, other: &Self) {
        self.calls += other.calls;
        for (own, other) in self.figures.iter_mut().zip(&other.figures) {
            own.sum = Some(own.sum.unwrap_or_default() + other.sum.unwrap_or_default());
            own.complete &= other.complete;
        }
    }

    fn show(&self, shown: &mut Object, nothing: Option<f64>) {
        shown.insert("modelCalls", self.calls);
        known(shown, FIGURES.into_iter().zip(self.figures), nothing);
    }
}

/// The days of an answer, each with the moment it starts for the member.
struct Days {
    dates: Vec<Date>,
    starts: Vec<Timestamp>,
}

impl Days {
    fn between(first: Date, last: Date, zone: &Zone) -> Self {
        let dates: Vec<_> = first
            .series(1.day())
            .take_while(|date| *date <= last)
            .collect();
        let start = |date: &Date| {
            let since = Date::constant(1970, 1, 1).duration_until(*date);
            Timestamp(zone.schedule(since.as_secs() * 1_000))
        };
        let starts = dates.iter().map(start).collect();
        Self { dates, starts }
    }
}

/// The member's own usage in every Space they belong to, or in the one the input names. Days are
/// cut here and handed to the query as moments, so the database never needs to know the member's
/// time zone, whose name it may not recognise.
async fn breakdown(call: Call, input: Value) -> Result<Value, Error> {
    // Every statement below is limited to the member's own rows in Spaces they belong to.
    let system = call
        .services
        .db
        .system("a member's usage across their Spaces");
    let user = &call.actor.user_id;
    let given = |name: &str| input.at(name).as_str();
    let sql = r#"SELECT "spaceId" FROM "space_members" WHERE "userId" = $1 AND ($2::text IS NULL OR "spaceId" = $2)"#;
    let rows = system.rows(sql, &[user, &given("spaceId")]).await?;
    let spaces = rows.iter().map(|row| row.try_get(0));
    let spaces: Vec<String> = spaces.collect::<Result<_, _>>()?;
    let now = Timestamp::now();
    let sql = r#"SELECT "timezone" FROM "user" WHERE "id" = $1"#;
    let zone = system.first(sql, &[user]).await?;
    let zone: Option<String> = zone.map(|row| row.try_get(0)).transpose()?.flatten();
    let zone = Zone::or_utc(zone.as_deref().unwrap_or("UTC"));
    let last = zone.local(now.0).date();
    let range = given("range").unwrap_or("30d");
    let length = match range {
        "today" => Some(1),
        "7d" => Some(7),
        "30d" => Some(30),
        _ => None,
    };
    let (provider, model, bot) = (given("provider"), given("model"), given("botId"));
    let first = if let Some(length) = length {
        last.saturating_sub((length - 1).days())
    } else {
        let sql = r#"SELECT MIN("createdAt") FROM "usage_records"
            WHERE "spaceId" = ANY($1) AND "userId" = $2 AND "fundingSource" = 'customer' AND "createdAt" <= $3
                AND ($4::text IS NULL OR "provider" = $4) AND ($5::text IS NULL OR "model" = $5)
                AND ($6::text IS NULL OR "botId" = $6)"#;
        let row = system
            .first(sql, &[&spaces, user, &now, &provider, &model, &bot])
            .await?;
        let at: Option<Timestamp> = row.map(|row| row.try_get(0)).transpose()?.flatten();
        at.map_or(last, |at| zone.local(at.0).date())
    };
    let days = Days::between(first, last, &zone);
    let since = days.starts.first().copied().filter(|_| length.is_some());
    let sql = BREAKDOWN
        .replace("{MEASURES}", MEASURES)
        .replace("{MEDIA}", MEDIA)
        .replace("{RUNS}", r#"COUNT(DISTINCT u."runId")::int AS runs"#)
        .replace(
            "{LARGEST}",
            r#"COALESCE(t."totalTokens", 0) DESC, t."modelCalls" DESC"#,
        );
    let row = system
        .first(
            &sql,
            &[
                &spaces,
                user,
                &now,
                &days.starts,
                &since,
                &provider,
                &model,
                &bot,
            ],
        )
        .await?;
    let row = row.ok_or_else(|| Failure::new("usage breakdown returned no row"))?;
    let section = |index: usize| -> Result<Value, Error> {
        Ok(row.try_get::<_, serde_json::Value>(index)?.into())
    };
    let long = last.duration_until(first).as_secs().abs() > 60 * 86_400;
    let monthly = length.is_none() && long;
    let answer: Object = [
        ("range", range.into()),
        ("totals", totals(&section(0)?)),
        ("modelOptions", section(4)?),
        ("models", each(&section(1)?, model_row)),
        ("routines", each(&section(5)?, routine_row)),
        ("overTimeUnit", if monthly { "month" } else { "day" }.into()),
        ("overTime", over_time(&section(2)?, &days.dates, monthly)),
        ("bots", each(&section(3)?, bot_row)),
    ]
    .into_iter()
    .collect();
    Ok(answer.into())
}

fn each(rows: &Value, shown: fn(&Value, &mut Object)) -> Value {
    let rows = rows.as_array().unwrap_or_default().iter().map(|row| {
        let mut object = Object::new();
        shown(row, &mut object);
        object
    });
    rows.collect::<Vec<_>>().into()
}

fn totals(row: &Value) -> Value {
    let mut shown = Object::new();
    let measures = Measures::read(row);
    let some = measures.calls != 0.0;
    let count = |name: &str| row.at(name).as_number().unwrap_or_default();
    shown.insert("runs", if some { count("runs") } else { 0.0 });
    if some {
        measures.show(&mut shown, None);
        shown.insert("unpricedCalls", count("unpricedCalls"));
    } else {
        Measures::NONE.show(&mut shown, None);
    }
    shown.into()
}

fn model_row(row: &Value, shown: &mut Object) {
    shown.insert("provider", row.at("provider").clone());
    shown.insert("model", row.at("model").clone());
    let measures = Measures::read(row);
    shown.insert("modelCalls", measures.calls);
    let cached = Figure {
        sum: row.at("cachedTokens").as_number(),
        complete: row.at("cachedComplete").is_truthy(),
    };
    let figures = FIGURES.into_iter().zip(measures.figures);
    known(shown, figures.chain([("cachedTokens", cached)]), None);
}

fn routine_row(row: &Value, shown: &mut Object) {
    shown.insert("id", row.at("routineId").clone());
    for name in ["name", "botName", "runs"] {
        shown.insert(name, row.at(name).clone());
    }
    Measures::read(row).show(shown, None);
}

fn bot_row(row: &Value, shown: &mut Object) {
    shown.insert("id", row.at("botId").clone());
    for name in ["name", "deleted", "runs"] {
        shown.insert(name, row.at(name).clone());
    }
    Measures::read(row).show(shown, None);
}

/// Every day or month in the range gets a point, so quiet stretches show as gaps.
fn over_time(rows: &Value, days: &[Date], monthly: bool) -> Value {
    let rows = rows.as_array().unwrap_or_default();
    // The database counts the days from one.
    let mut measured: Vec<(usize, &Value)> = rows
        .iter()
        .filter_map(|row| Some((row.at("day").as_number()?.to_string().parse().ok()?, row)))
        .collect();
    measured.sort_by_key(|(day, _)| *day);
    let mut measured = measured.into_iter().peekable();
    let mut points: Vec<(Date, Measures)> = Vec::new();
    let days = if rows.is_empty() { &[] } else { days };
    for (index, day) in days.iter().enumerate() {
        let date = if monthly { day.first_of_month() } else { *day };
        if points.last().is_none_or(|(last, _)| *last != date) {
            points.push((date, Measures::NONE));
        }
        while let Some((_, row)) = measured.next_if(|(at, _)| *at == index + 1) {
            if let Some((_, point)) = points.last_mut() {
                point.add(&Measures::read(row));
            }
        }
    }
    let points = points.into_iter().map(|(date, measures)| {
        let mut shown: Object = [("date", date.to_string())].into_iter().collect();
        measures.show(&mut shown, Some(0.0));
        shown
    });
    points.collect::<Vec<_>>().into()
}
