//! Member-scoped management for signed host requests.
use crate::{
    catalog::{Catalog, Edit, Record, Status, managed_id},
    model::{Retention, Visibility},
    proof::Verified,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
fn iso(t: i64) -> Option<String> {
    DateTime::from_timestamp(t, 0).map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

pub fn summary(row: &Record, base: &str) -> Value {
    let visible = row.visible(Utc::now().timestamp());
    let mut item = json!({
        "id":row.id,"owner":row.owner,"source":row.source,"created":iso(row.created),
        "title":row.title,"revision":row.revision,"status":row.status,
        "kind":row.manifest.kind,"visibility":row.manifest.visibility,
        "expires_at":row.expires_at.and_then(iso),"on_expire":row.on_expire,
    });
    if visible {
        item["url"] = json!(format!("{base}/v/{}", row.id));
    } else if row.status == Status::Active {
        item["status"] = json!("expired");
    }
    item
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Details {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Revoke {
    id: String,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    id: String,
    revision: u64,
    expires_at: Option<DateTime<Utc>>,
    on_expire: Option<Retention>,
}

pub async fn manage(v: &Verified, db: &dyn Catalog, base: &str) -> Result<Value> {
    let args = v.args.clone();
    let (id, edit) = match v.tool.as_str() {
        "list_my_artifacts" | "list_artifacts" => {
            let List { cursor } = serde_json::from_value(args)?;
            let own = v.tool == "list_my_artifacts";
            ensure!(own || v.admin, "unavailable");
            let page = db
                .list(own.then_some(v.owner.as_str()), cursor.as_deref())
                .await?;
            let mut items = Vec::new();
            for row in page.items {
                // An issuer migration can leave older records on the same page.
                if row.source.issuer != v.source.issuer {
                    continue;
                }
                row.authorize(&v.owner, !own && v.admin)?;
                items.push(summary(&row, base));
            }
            return Ok(json!({"items":items,"cursor":page.cursor}));
        }
        "get_artifact" => (serde_json::from_value::<Details>(args)?.id, None),
        "revoke_artifact" => {
            let a: Revoke = serde_json::from_value(args)?;
            (a.id, Some((a.revision, Edit::Revoke)))
        }
        "update_expiration" => {
            ensure!(args.get("expires_at").is_some(), "missing deadline");
            let a: Update = serde_json::from_value(args)?;
            ensure!(
                a.expires_at.is_some() || a.on_expire.is_none(),
                "missing deadline"
            );
            ensure!(
                a.expires_at.is_none_or(|d| d.timestamp_subsec_nanos() == 0),
                "whole seconds only"
            );
            let d = a.expires_at.map(|d| d.timestamp());
            let mut row = authorized(v, db, &a.id).await?;
            ensure!(
                v.public || row.manifest.visibility == Visibility::Private,
                "public editing disabled"
            );
            let change = Edit::Deadline(d, a.on_expire.unwrap_or(row.on_expire));
            row.change(
                &v.owner,
                v.admin,
                a.revision,
                Utc::now().timestamp(),
                change,
            )?;
            db.save(&row).await?;
            return Ok(summary(&row, base));
        }
        _ => bail!("unsupported operation"),
    };
    let mut row = authorized(v, db, &id).await?;
    if let Some((revision, change)) = edit {
        row.change(&v.owner, v.admin, revision, Utc::now().timestamp(), change)?;
        db.save(&row).await?;
    }
    let mut item = summary(&row, base);
    item["changes"] = json!(row.changes);
    Ok(item)
}

async fn authorized(v: &Verified, db: &dyn Catalog, id: &str) -> Result<Record> {
    ensure!(managed_id(id), "unavailable");
    let row = db.get(id).await?.context("unavailable")?;
    ensure!(
        row.id == id && row.source.issuer == v.source.issuer,
        "unavailable"
    );
    row.authorize(&v.owner, v.admin)?;
    Ok(row)
}
