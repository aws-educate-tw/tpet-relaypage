//! Dedicated tools runtime. Never log payloads, signed tickets, identifiers or raw service errors.
use crate::{
    catalog::{Catalog, managed_id},
    model::{NEVER, valid_id},
    publish,
    storage::Storage,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, SecondsFormat, Utc};
use lambda_runtime::{LambdaEvent, service_fn};
use serde_json::{Value, json};
use std::{env, sync::Arc};
use tpet_relaypage::{
    manage::manage,
    proof::{self, Policy, Verified},
};
struct Target {
    policy: Policy,
    client: aws_sdk_dynamodb::Client,
    receipts: String,
    base: String,
    db: Arc<dyn Catalog>,
    store: Arc<dyn Storage>,
}

impl Target {
    async fn handle(&self, event: LambdaEvent<Value>) -> Result<Value> {
        let ctx = event.context.client_context.context("missing origin")?;
        let now = Utc::now().timestamp();
        let v = self.policy.verify(&ctx.custom, event.payload, now)?;
        proof::consume(&self.client, &self.receipts, &v.request_id, now).await?;
        match v.tool.as_str() {
            "get_artifact" => lookup(v, self.store.as_ref(), self.db.as_ref(), &self.base).await,
            "publish_html" | "begin_video" | "publish_video" => {
                publish::dispatch(&v, self.store.as_ref(), self.db.as_ref(), &self.base).await
            }
            _ => manage(&v, self.db.as_ref(), &self.base).await,
        }
    }
}

/// Only lookups accept a viewer URL. Compare the original bytes, without
/// following a URL or normalizing user input into a different path.
pub(crate) async fn lookup(
    v: Verified,
    store: &dyn Storage,
    db: &dyn Catalog,
    base: &str,
) -> Result<Value> {
    ensure!(
        v.tool == "get_artifact" && v.args.as_object().is_some_and(|o| o.len() == 1),
        "invalid lookup"
    );
    let input = v.args["id"].as_str().context("missing id")?;
    let id = if let Some(path) = input.strip_prefix(base) {
        ensure!(
            base.starts_with("https://")
                && url::Url::parse(base)?.origin().ascii_serialization() == base,
            "invalid origin"
        );
        path.strip_prefix("/v/").context("invalid link")?
    } else {
        input
    };
    if managed_id(id) {
        let request = Verified {
            args: json!({"id":id}),
            ..v
        };
        return manage(&request, db, base).await;
    }
    // A legacy publisher fingerprint does not identify a person. Never expose
    // it, grant ownership, or enumerate the bucket to infer missing history.
    ensure!(v.admin && valid_id(id), "unavailable");
    let object = store
        .head(&format!("live/{id}"))
        .await?
        .context("unavailable")?;
    let deadline = id[..10].parse::<i64>()?;
    let expires = (deadline != NEVER)
        .then(|| DateTime::from_timestamp(deadline, 0))
        .flatten()
        .map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true));
    let expired = deadline <= Utc::now().timestamp();
    let mut item = json!({
        "id":id, "legacy":true, "read_only":true, "owner":"unknown",
        "kind":object.manifest.kind, "visibility":object.manifest.visibility,
        "status":if expired { "expired" } else { "active" },
        "expires_at":expires, "on_expire":if id.as_bytes()[10] == b'a' { "archive" } else { "delete" },
    });
    if !expired {
        item["url"] = json!(format!("{base}/v/{id}"));
    }
    Ok(item)
}

pub async fn run(
    config: &aws_config::SdkConfig,
    store: Arc<dyn Storage>,
    catalog: Option<Arc<dyn Catalog>>,
) -> Result<()> {
    let target = Arc::new(Target {
        policy: serde_json::from_str(&env::var("RELAYPAGE_TOOLS")?)?,
        client: aws_sdk_dynamodb::Client::new(config),
        receipts: env::var("RELAYPAGE_RECEIPTS")?,
        db: catalog.context("catalog required")?,
        base: env::var("RELAYPAGE_URL")?,
        store,
    });
    lambda_runtime::run(service_fn(move |event| {
        let target = target.clone();
        async move {
            // No request, signed ticket, AWS error or identifier in logs.
            Ok::<_, std::io::Error>(
                target
                    .handle(event)
                    .await
                    .unwrap_or_else(|_| json!({"error":"Request unavailable"})),
            )
        }
    }))
    .await
    .map_err(|_| anyhow::anyhow!("Tool runtime failed"))
}
