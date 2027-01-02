//! Dedicated tools runtime. Never log payloads, signed tickets, identifiers or raw service errors.
use crate::{catalog::Catalog, publish, storage::Storage};
use anyhow::{Context, Result};
use chrono::Utc;
use lambda_runtime::{LambdaEvent, service_fn};
use serde_json::{Value, json};
use std::{env, sync::Arc};
use tpet_relaypage::{
    manage::manage,
    proof::{self, Policy},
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
            "publish_html" | "begin_video" | "publish_video" => {
                publish::dispatch(&v, self.store.as_ref(), self.db.as_ref(), &self.base).await
            }
            _ => manage(&v, self.db.as_ref(), &self.base).await,
        }
    }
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
