//! Publish only host-confirmed content. Upload tickets stay between the host and storage.
use crate::storage::Storage;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use tpet_relaypage::manage::summary;
use tpet_relaypage::{
    catalog::{Catalog, Record, Status, managed_id},
    model::{Kind, Request, Retention, Ticket, Visibility, digest, random_hex},
    proof::Verified,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upload {
    title: String,
    html: Option<String>,
    size: Option<u64>,
    sha256: Option<String>,
    #[serde(default)]
    visibility: Visibility,
    expires_at: Option<DateTime<Utc>>,
    on_expire: Option<Retention>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    upload_id: String,
}

fn prepare(v: &Verified) -> Result<(Record, Option<String>)> {
    let args: Upload = serde_json::from_value(v.args.clone())?;
    ensure!(
        !args.title.trim().is_empty()
            && args.title.chars().count() <= 120
            && !args.title.chars().any(char::is_control),
        "invalid title"
    );
    ensure!(
        args.visibility == Visibility::Private || v.public,
        "private only"
    );
    let (kind, size, sha256) = match (v.tool.as_str(), &args.html, args.size, args.sha256) {
        ("publish_html", Some(html), None, None) => {
            (Kind::Html, html.len() as u64, digest(html.as_bytes()))
        }
        ("begin_video", None, Some(size), Some(hash)) => (Kind::Mp4, size, hash),
        _ => bail!("invalid upload"),
    };
    let request = Request {
        kind,
        size,
        sha256,
        visibility: args.visibility,
        expires_at: args.expires_at,
        on_expire: args.on_expire,
    };
    let created = Utc::now().timestamp();
    let id = format!("9999999999m{}", random_hex());
    // Never put the requester's identity or Slack context into object metadata.
    let (_, manifest) = request.prepare(digest(id.as_bytes()), created)?;
    if let Some(html) = &args.html {
        ensure!(manifest.check_content(html.as_bytes()), "invalid HTML");
    }
    let row = Record {
        id,
        manifest,
        created,
        owner: v.owner.clone(),
        source: v.source.clone(),
        title: args.title,
        expires_at: args.expires_at.map(|t| t.timestamp()),
        on_expire: args.on_expire.unwrap_or_default(),
        status: Status::Pending,
        revision: 1,
        changes: vec![],
        archive_copied: false,
        retired_at: None,
    };
    Ok((row, args.html))
}

async fn put_html(ticket: Ticket, html: String) -> Result<()> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut put = client.put(ticket.upload_url);
    for (name, value) in ticket.headers {
        put = put.header(name, value);
    }
    let result = put
        .body(html)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    ensure!(result.status() == reqwest::StatusCode::OK, "upload failed");
    Ok(())
}

async fn activate(
    actor: &str,
    row: &mut Record,
    store: &dyn Storage,
    catalog: &dyn Catalog,
) -> Result<()> {
    let now = Utc::now().timestamp();
    // Bound the upload window well inside the 15-minute pending cleanup deadline.
    ensure!(
        row.status == Status::Pending
            && now < row.created + 600
            && row.expires_at.is_none_or(|end| now < end),
        "upload closed"
    );
    let stage = format!("stage/{}", row.id);
    let live = format!("live/{}", row.id);
    let object = store.head(&stage).await?.context("upload missing")?;
    ensure!(object.manifest == row.manifest, "upload mismatch");
    if row.manifest.kind == Kind::Mp4 {
        let end = row.manifest.size.min(4096) - 1;
        let bytes = store.read(&stage, &object.etag, 0, end).await?;
        ensure!(row.manifest.check_content(&bytes), "invalid video");
    }
    match store.head(&live).await? {
        Some(existing) => ensure!(existing.manifest == row.manifest, "different destination"),
        None => store.copy(&stage, &live, &object.etag).await?,
    }
    row.activate(actor, Utc::now().timestamp())?;
    catalog.save(row).await?;
    // Stage lifecycle also removes leftovers after a successful publication.
    let _ = store.remove(&stage).await;
    Ok(())
}

pub async fn dispatch(
    verified: &Verified,
    store: &dyn Storage,
    catalog: &dyn Catalog,
    base: &str,
) -> Result<Value> {
    let tool = verified.tool.as_str();
    let mut row = if tool == "publish_video" {
        let Completion { upload_id } = serde_json::from_value(verified.args.clone())?;
        ensure!(managed_id(&upload_id), "invalid upload");
        let row = catalog.get(&upload_id).await?.context("upload missing")?;
        row.authorize(&verified.owner, false)?;
        ensure!(
            row.id == upload_id
                && row.source == verified.source
                && row.manifest.kind == Kind::Mp4
                && (row.manifest.visibility == Visibility::Private || verified.public),
            "upload unavailable"
        );
        row
    } else {
        let (row, html) = prepare(verified)?;
        catalog.save(&row).await?;
        let ticket = store.ticket(row.id.clone(), row.manifest.clone()).await?;
        let Some(html) = html else {
            return Ok(
                json!({"upload_id":ticket.id, "upload_url":ticket.upload_url,
                              "headers":ticket.headers}),
            );
        };
        put_html(ticket, html).await?;
        row
    };
    activate(&verified.owner, &mut row, store, catalog).await?;
    Ok(summary(&row, base))
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
