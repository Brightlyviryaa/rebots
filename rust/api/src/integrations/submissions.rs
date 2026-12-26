//! The plugins and tool servers that people propose for everyone. Mirrors `listPluginSubmissions`
//! and `countPluginSubmissions` in `apps/api/src/integrations/plugin-submissions.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use super::plugins::source::Source;
use crate::auth::admins::require_admin;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::present;

const STATUSES: [&str; 3] = ["pending", "approved", "rejected"];

fn page(source: &str) -> Result<Value, Error> {
    let source = Source::parse(source).map_err(Failure::new)?;
    Ok(source.page().into())
}

fn shown(row: &Row) -> Result<Object, Error> {
    let text = |index| Ok::<_, Error>(row.try_get::<_, Option<String>>(index)?);
    let time = |index| {
        Ok::<_, Error>(
            row.try_get::<_, Option<Timestamp>>(index)?
                .map(Timestamp::iso),
        )
    };
    let filled = |text: Option<String>| text.filter(|text| !text.is_empty());
    let claim = filled(text(13)?).map(|slug| {
        let status = Ok::<_, Error>(Value::from(text(14)?));
        let claim = [("slug", Value::from(slug)), ("status", status?)];
        Ok::<_, Error>(claim.into_iter().collect::<Object>())
    });
    let related: Vec<String> = row.try_get(15)?;
    let related = related.iter().map(|source| page(source));
    let related = related.collect::<Result<Vec<_>, _>>()?;
    let source = match filled(text(7)?) {
        Some(source) => page(&source)?,
        None => text(8)?.into(),
    };
    let category = filled(text(3)?).map_or(Value::Undefined, Value::from);
    Ok(present([
        ("id", text(0)?.into()),
        ("email", text(1)?.into()),
        ("name", text(2)?.into()),
        ("category", category),
        ("website", text(4)?.into()),
        ("logo", text(5)?.into()),
        ("claim", text(6)?.into()),
        ("relatedClaim", claim.transpose()?.into()),
        ("relatedPlugins", related.into()),
        ("source", source),
        ("description", text(9)?.into()),
        ("testing", text(10)?.into()),
        ("status", text(11)?.into()),
        ("reason", text(12)?.into()),
        ("createdAt", time(16)?.into()),
        ("reviewedAt", time(17)?.into()),
    ]))
}

/// `$1` belongs to what follows.
const READ: &str = r#"SELECT sent."id", sent."email", sent."name", sent."category", sent."website", sent."logo", sent."claim",
        sent."source", sent."endpoint", sent."description", sent."testing", sent."status", sent."reason",
        claim."claim", claim."status",
        ARRAY(SELECT plugin."source" FROM "plugin_submissions" AS plugin
            WHERE plugin."pageSubmissionId" = sent."id" AND plugin."source" <> ''
            GROUP BY plugin."source" ORDER BY min(plugin."createdAt")),
        sent."createdAt", sent."reviewedAt"
    FROM "plugin_submissions" AS sent LEFT JOIN "plugin_submissions" AS claim ON claim."id" = sent."pageSubmissionId""#;

/// One that was just decided on, without the plugins that belong to it.
pub async fn decided(call: &Call, id: &str) -> Result<Value, Error> {
    let sql = format!(r#"{READ} WHERE sent."id" = $1"#);
    let row = call.db.first(&sql, &[&id]).await?.ok_or(Error::Missing)?;
    let shown = shown(&row)?;
    let own = shown.iter().filter(|(key, _)| *key != "relatedPlugins");
    let own = own.map(|(key, value)| (key, value.clone()));
    Ok(own.collect::<Object>().into())
}

/// Those that wait start with the oldest, and the others with the newest.
pub async fn list(call: &Call, status: &str) -> Result<Value, Error> {
    require_admin(call).await?;
    let order = if status == "pending" { "ASC" } else { "DESC" };
    let sql = format!(
        r#"{READ} WHERE sent."status" = $1 ORDER BY sent."createdAt" {order}, sent."id" LIMIT 200"#
    );
    let rows = call.db.rows(&sql, &[&status]).await?;
    let sent = rows.iter().map(|row| shown(row).map(Value::from));
    let sent = sent.collect::<Result<Vec<_>, _>>()?;
    Ok(sent.into())
}

pub async fn counts(call: &Call) -> Result<Value, Error> {
    require_admin(call).await?;
    let sql = r#"SELECT "status", count(*) FROM "plugin_submissions" GROUP BY "status""#;
    let mut counts: Object = STATUSES.map(|status| (status, 0.0)).into_iter().collect();
    for row in call.db.rows(sql, &[]).await? {
        let status: &str = row.try_get(0)?;
        if STATUSES.contains(&status) {
            counts.insert(status, row.try_get::<_, i64>(1)? as f64);
        }
    }
    Ok(counts.into())
}
