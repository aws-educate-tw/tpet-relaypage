//! Managed-link catalog. Secondary indexes contain keys only and never authorize a read.
use crate::catalog::{Catalog, Page, Record, Status, managed_id};
use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use aws_sdk_dynamodb::{Client, types::AttributeValue as Value};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chrono::Utc;
use std::collections::HashMap;

type Item = HashMap<String, Value>;

pub struct Dynamo {
    pub client: Client,
    pub table: String,
}

fn id(item: &Item) -> Result<&str> {
    match item.get("id") {
        Some(Value::S(s)) if managed_id(s) => Ok(s),
        _ => bail!("invalid record key"),
    }
}

fn encode(row: &Record) -> Result<Item> {
    ensure!(
        managed_id(&row.id) && !row.owner.is_empty() && row.revision > 0,
        "invalid record"
    );
    ensure!(
        (row.status == Status::Retired) == row.retired_at.is_some(),
        "invalid retirement"
    );
    let mut item = Item::from([
        ("id".into(), Value::S(row.id.clone())),
        ("owner".into(), Value::S(row.owner.clone())),
        ("created".into(), Value::N(row.created.to_string())),
        ("revision".into(), Value::N(row.revision.to_string())),
        ("payload".into(), Value::S(serde_json::to_string(row)?)),
    ]);
    if let Some(due) = row.due() {
        item.insert("queue".into(), Value::S("due".into()));
        item.insert("due".into(), Value::N(due.to_string()));
    }
    if let Some(ttl) = row.ttl() {
        item.insert("ttl".into(), Value::N(ttl.to_string()));
    }
    Ok(item)
}

fn decode(mut item: Item) -> Result<Record> {
    let Some(Value::S(payload)) = item.remove("payload") else {
        bail!("missing catalog payload");
    };
    let row: Record = serde_json::from_str(&payload)?;
    let mut expected = encode(&row)?;
    expected.remove("payload");
    ensure!(item == expected, "inconsistent catalog record");
    Ok(row)
}

// Rebuild only the key fields for the caller's authorized scope.
fn start(owner: Option<&str>, cursor: &str) -> Result<Item> {
    ensure!(cursor.len() <= 1024, "invalid cursor");
    let (key, scope): (String, Option<(String, i64)>) =
        serde_json::from_slice(&B64.decode(cursor)?)?;
    ensure!(managed_id(&key), "invalid cursor");
    let mut item = Item::from([("id".into(), Value::S(key))]);
    match (owner, scope) {
        (None, None) => (),
        (Some(who), Some((user, created))) if user == who => {
            item.insert("owner".into(), Value::S(user));
            item.insert("created".into(), Value::N(created.to_string()));
        }
        _ => bail!("wrong cursor scope"),
    }
    Ok(item)
}

fn next(owner: Option<&str>, key: &Item) -> Result<String> {
    let scope = match owner {
        Some(user) => {
            let Some(Value::N(n)) = key.get("created") else {
                bail!("missing creation time");
            };
            Some((user, n.parse::<i64>()?))
        }
        None => None,
    };
    Ok(B64.encode(serde_json::to_vec(&(id(key)?, scope))?))
}

#[async_trait]
impl Catalog for Dynamo {
    async fn get(&self, key: &str) -> Result<Option<Record>> {
        ensure!(managed_id(key), "invalid record key");
        let result = self
            .client
            .get_item()
            .table_name(&self.table)
            .key("id", Value::S(key.into()))
            .consistent_read(true)
            .send()
            .await?;
        let row = result.item.map(decode).transpose()?;
        ensure!(row.as_ref().is_none_or(|r| r.id == key), "wrong record");
        Ok(row.filter(|r| r.ttl().is_none_or(|t| t > Utc::now().timestamp())))
    }

    async fn save(&self, row: &Record) -> Result<()> {
        let mut put = self
            .client
            .put_item()
            .table_name(&self.table)
            .set_item(Some(encode(row)?));
        if row.revision == 1 {
            ensure!(row.status == Status::Pending, "expected pending upload");
            put = put.condition_expression("attribute_not_exists(id)");
        } else {
            let now = Utc::now().timestamp();
            let check =
                "#rev = :prev AND #owner = :who AND #created = :at AND attribute_not_exists(#ttl)";
            put = put
                .expression_attribute_names("#rev", "revision")
                .expression_attribute_names("#owner", "owner")
                .expression_attribute_names("#created", "created")
                .expression_attribute_names("#ttl", "ttl")
                .expression_attribute_names("#due", "due")
                .expression_attribute_values(":prev", Value::N((row.revision - 1).to_string()))
                .expression_attribute_values(":who", Value::S(row.owner.clone()))
                .expression_attribute_values(":at", Value::N(row.created.to_string()))
                .expression_attribute_values(":now", Value::N(now.to_string()));
            let guard = match row.status {
                Status::Pending => bail!("cannot reopen a publication"),
                Status::Active | Status::Revoked => {
                    ensure!(row.expires_at.is_none_or(|t| t > now), "already expired");
                    "(attribute_not_exists(#due) OR #due > :now)"
                }
                Status::Retiring | Status::Retired => "#due <= :now",
            };
            put = put.condition_expression(format!("{check} AND {guard}"));
        }
        put.send().await.context("catalog write not confirmed")?;
        Ok(())
    }

    async fn list(&self, owner: Option<&str>, cursor: Option<&str>) -> Result<Page> {
        let start = cursor.map(|s| start(owner, s)).transpose()?;
        let mut items = Vec::new();
        let last = if let Some(user) = owner {
            ensure!(!user.is_empty(), "missing owner");
            let page = self
                .client
                .query()
                .table_name(&self.table)
                .index_name("owner-created")
                .key_condition_expression("#owner = :user")
                .expression_attribute_names("#owner", "owner")
                .expression_attribute_values(":user", Value::S(user.to_owned()))
                .scan_index_forward(false)
                .limit(10)
                .set_exclusive_start_key(start)
                .send()
                .await?;
            for key in page.items() {
                if let Some(row) = self.get(id(key)?).await? {
                    ensure!(row.owner == user, "inconsistent owner");
                    items.push(row);
                }
            }
            page.last_evaluated_key
        } else {
            let page = self
                .client
                .scan()
                .table_name(&self.table)
                .consistent_read(true)
                .limit(10)
                .set_exclusive_start_key(start)
                .send()
                .await?;
            for item in page.items.unwrap_or_default() {
                let row = decode(item)?;
                if row.ttl().is_none_or(|t| t > Utc::now().timestamp()) {
                    items.push(row);
                }
            }
            page.last_evaluated_key
        };
        let cursor = last
            .as_ref()
            .filter(|k| !k.is_empty())
            .map(|k| next(owner, k))
            .transpose()?;
        Ok(Page { items, cursor })
    }

    async fn due(&self, now: i64) -> Result<Vec<Record>> {
        let page = self
            .client
            .query()
            .table_name(&self.table)
            .index_name("due")
            .key_condition_expression("#queue = :queue AND #due <= :now")
            .expression_attribute_names("#queue", "queue")
            .expression_attribute_names("#due", "due")
            .expression_attribute_values(":queue", Value::S("due".into()))
            .expression_attribute_values(":now", Value::N(now.to_string()))
            .limit(100)
            .send()
            .await?;
        let mut due = Vec::new();
        for key in page.items() {
            if let Some(row) = self.get(id(key)?).await?
                && row.due().is_some_and(|time| time <= now)
            {
                due.push(row);
            }
        }
        Ok(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_dynamodb::config::{BehaviorVersion, Credentials, Region};
    use axum::{Json, Router, body::Bytes, routing::post};
    use serde_json::{Value as JsonValue, json};

    fn pending() -> Record {
        serde_json::from_value(json!({
            "id": format!("9999999999m{}", "f".repeat(32)), "owner": "alice",
            "source": {"issuer":"pool","client_id":"app","agent":"bot","workspace":"test",
                       "user":"user","channel":"test","thread":"1","message":"2"},
            "title":"Demo", "created": Utc::now().timestamp(), "revision":1, "status":"pending",
            "manifest":{"kind":"html","size":5,"sha256":"0".repeat(64),"visibility":"private","owner":"test"},
            "on_expire":"delete", "changes":[]
        })).unwrap()
    }

    #[test]
    fn retirement_removes_due_keys_and_only_then_enables_ttl() {
        let mut r = pending();
        let mut item = encode(&r).unwrap();
        assert!(!item.contains_key("ttl"));
        item.insert("owner".into(), Value::S("bob".into()));
        assert!(decode(item).is_err());
        r.activate("alice", r.created).unwrap();
        assert!(!encode(&r).unwrap().contains_key("queue"));
        r.change("alice", false, 2, r.created, crate::catalog::Edit::Revoke)
            .unwrap();
        r.claim(r.created).unwrap();
        assert_eq!(encode(&r).unwrap()["due"], Value::N("0".into()));
        r.finish(r.created).unwrap();
        let item = encode(&r).unwrap();
        assert!(
            item.contains_key("ttl") && !item.contains_key("due") && !item.contains_key("queue")
        );
        assert_eq!(decode(item).unwrap().status, Status::Retired);
    }

    #[tokio::test]
    async fn writes_are_conditional_and_stale_index_results_are_rechecked() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let current = std::sync::Arc::new(std::sync::Mutex::new(JsonValue::Null));
        let mock = Router::new().route(
            "/",
            post(move |request: Bytes| {
                let tx = tx.clone();
                let current = current.clone();
                async move {
                    let request: JsonValue = serde_json::from_slice(&request).unwrap();
                    let mut item = current.lock().unwrap();
                    let response = if request.get("IndexName").is_some() {
                        json!({"Items":[{"id": item["id"]}]})
                    } else if request.get("Key").is_some() {
                        json!({"Item": *item})
                    } else {
                        if let Some(saved) = request.get("Item") {
                            *item = saved.clone();
                        }
                        json!({})
                    };
                    tx.send(request).unwrap();
                    Json(response)
                }
            }),
        );
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = aws_sdk_dynamodb::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new("test", "example", None, None, "test"))
            .endpoint_url(format!("http://{}", server.local_addr().unwrap()))
            .build();
        let task = tokio::spawn(async move { axum::serve(server, mock).await.unwrap() });
        let db = Dynamo {
            client: Client::from_conf(config),
            table: "links".into(),
        };
        let mut row = pending();
        db.save(&row).await.unwrap();
        assert_eq!(
            rx.recv().await.unwrap()["ConditionExpression"],
            "attribute_not_exists(id)"
        );
        row.activate("alice", row.created).unwrap();
        db.save(&row).await.unwrap();
        let saved = rx.recv().await.unwrap();
        assert_eq!(saved["ExpressionAttributeValues"][":prev"]["N"], "1");
        assert!(
            saved["ConditionExpression"]
                .as_str()
                .unwrap()
                .contains("#due > :now")
        );
        let cursor = next(Some("alice"), &encode(&row).unwrap()).unwrap();
        assert!(db.list(Some("bob"), Some(&cursor)).await.is_err());
        assert!(db.list(None, Some(&cursor)).await.is_err());
        let list = db.list(Some("alice"), Some(&cursor)).await.unwrap();
        assert_eq!(list.items[0].owner, "alice");
        let page = rx.recv().await.unwrap();
        assert_eq!(page["IndexName"], "owner-created");
        assert_eq!(page["ExclusiveStartKey"]["owner"]["S"], "alice");
        assert_eq!(page["Limit"], 10);
        assert_eq!(rx.recv().await.unwrap()["ConsistentRead"], true);
        db.list(None, None).await.unwrap();
        assert_eq!(rx.recv().await.unwrap()["Limit"], 10);
        assert!(db.due(row.created).await.unwrap().is_empty());
        assert_eq!(rx.recv().await.unwrap()["IndexName"], "due");
        assert_eq!(rx.recv().await.unwrap()["ConsistentRead"], true);
        assert!(db.list(Some("bob"), None).await.is_err());
        task.abort();
    }
}
