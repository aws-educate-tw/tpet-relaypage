//! A host attests the Slack event and exact operation. Gateway policy also
//! compares actor_sub to the authenticated OAuth principal on every invocation.
use crate::catalog::Source;
use anyhow::{Result, ensure};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    actor_sub: String,
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    actor_sub: String,
    agent: String,
    client_id: String,
    workspace: String,
    user: String,
    channel: String,
    thread: String,
    message: String,
    tool: String,
    issued_at: i64,
    request_id: String,
    confirmed: bool,
    args: Value,
}

#[derive(Deserialize)]
pub struct Policy {
    pub issuer: String,
    pub gateway_id: String,
    pub workspace: String,
    pub client_id: String,
    pub agent: String,
    pub public_key: String,
    pub admins: Vec<String>,
    pub public_enabled: bool,
}

pub struct Verified {
    pub owner: String,
    pub source: Source,
    pub admin: bool,
    pub public: bool,
    pub request_id: String,
    pub tool: String,
    pub args: Value,
}

fn slack_id(value: &str) -> bool {
    (2..=32).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn timestamp(value: &str) -> bool {
    value.split_once('.').is_some_and(|(a, b)| {
        (1..=12).contains(&a.len())
            && b.len() == 6
            && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
    })
}

impl Policy {
    /// Use a distinct host key for each deployment. Consume request_id
    /// conditionally before dispatch, including for reads.
    pub fn verify(
        &self,
        fields: &HashMap<String, String>,
        input: Value,
        now: i64,
    ) -> Result<Verified> {
        ensure!(
            !self.issuer.is_empty()
                && !self.gateway_id.is_empty()
                && !self.agent.is_empty()
                && !self.client_id.is_empty()
                && fields.get("bedrockAgentCoreGatewayId") == Some(&self.gateway_id),
            "untrusted gateway"
        );
        let envelope: Envelope = serde_json::from_value(input)?;
        let key = UnparsedPublicKey::new(&ED25519, hex::decode(&self.public_key)?);
        key.verify(
            envelope.payload.as_bytes(),
            &hex::decode(envelope.signature)?,
        )
        .map_err(|_| anyhow::anyhow!("invalid proof"))?;
        let p: Proof = serde_json::from_str(&envelope.payload)?;
        ensure!(
            p.tool.len() <= 32
                && fields.get("bedrockAgentCoreToolName")
                    == Some(&format!("Relaypage___{}", p.tool)),
            "wrong action"
        );
        ensure!(
            p.actor_sub == envelope.actor_sub
                && (1..=128).contains(&p.actor_sub.len())
                && p.actor_sub
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:@+".contains(&b))
                && p.client_id == self.client_id
                && p.agent == self.agent,
            "wrong caller"
        );
        ensure!(
            p.workspace == self.workspace
                && slack_id(&p.workspace)
                && slack_id(&p.user)
                && slack_id(&p.channel)
                && timestamp(&p.thread)
                && timestamp(&p.message),
            "missing origin"
        );
        ensure!(
            p.issued_at >= now - 60
                && p.issued_at <= now + 5
                && p.request_id.len() == 32
                && p.request_id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid receipt"
        );
        let admin = self.admins.contains(&p.actor_sub);
        let write = match p.tool.as_str() {
            "get_artifact" | "list_my_artifacts" => false,
            "list_artifacts" if admin => false,
            "publish_html" | "begin_video" | "publish_video" | "revoke_artifact"
            | "update_expiration" => true,
            _ => anyhow::bail!("unavailable tool"),
        };
        ensure!(
            p.confirmed == write && p.args.is_object(),
            "invalid confirmation"
        );
        Ok(Verified {
            owner: p.actor_sub,
            admin,
            public: self.public_enabled,
            tool: p.tool,
            request_id: p.request_id,
            args: p.args,
            source: Source {
                issuer: self.issuer.clone(),
                client_id: p.client_id,
                agent: p.agent,
                workspace: p.workspace,
                user: p.user,
                channel: p.channel,
                thread: p.thread,
                message: p.message,
            },
        })
    }
}

#[cfg(feature = "cloud")]
pub async fn consume(
    client: &aws_sdk_dynamodb::Client,
    table: &str,
    request_id: &str,
    now: i64,
) -> Result<()> {
    use aws_sdk_dynamodb::types::AttributeValue;
    client
        .put_item()
        .table_name(table)
        .item("id", AttributeValue::S(request_id.into()))
        .item("ttl", AttributeValue::N((now + 600).to_string()))
        .condition_expression("attribute_not_exists(id)")
        .send()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    fn sample() -> (Policy, Ed25519KeyPair, Value) {
        let key = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
        let policy = Policy {
            issuer: "example".into(),
            gateway_id: "gateway".into(),
            workspace: "TEXAMPLE".into(),
            client_id: "client".into(),
            agent: "Assistant".into(),
            public_key: hex::encode(key.public_key()),
            admins: vec!["operator".into()],
            public_enabled: false,
        };
        let data = json!({"actor_sub":"author","agent":"Assistant","client_id":"client",
        "workspace":"TEXAMPLE","user":"UONE","channel":"CTEST","thread":"10.123456",
        "message":"11.123456","tool":"publish_html","confirmed":true,
        "args":{"html":"<main>Hi</main>"},"issued_at":100,"request_id":"a".repeat(32)});
        (policy, key, data)
    }

    fn call(policy: &Policy, key: &Ed25519KeyPair, data: &Value, now: i64) -> Result<Verified> {
        let body = data.to_string();
        let request = json!({"actor_sub":"author","payload":body,"signature":hex::encode(key.sign(body.as_bytes()))});
        let fields = HashMap::from([
            (
                "bedrockAgentCoreToolName".into(),
                format!("Relaypage___{}", data["tool"].as_str().unwrap()),
            ),
            ("bedrockAgentCoreGatewayId".into(), "gateway".into()),
        ]);
        policy.verify(&fields, request, now)
    }

    #[test]
    fn verified_actor_and_origin_are_distinct() {
        let (policy, key, data) = sample();
        let v = call(&policy, &key, &data, 100).unwrap();
        assert_eq!(v.owner, "author");
        assert_eq!(v.source.user, "UONE");
        assert!(!v.public && !v.admin);
        for (attr, value) in [
            ("actor_sub", json!("other")),
            ("workspace", json!("TOTHER")),
            ("client_id", json!("other")),
            ("confirmed", json!(false)),
            ("message", Value::Null),
            ("tool", json!("unknown")),
            ("request_id", json!("short")),
        ] {
            let mut altered = data.clone();
            altered[attr] = value;
            assert!(call(&policy, &key, &altered, 100).is_err());
        }
    }

    #[test]
    fn reject_wrong_signer_admin_and_stale_requests() {
        let (policy, key, mut data) = sample();
        assert!(call(&policy, &sample().1, &data, 100).is_err());
        assert!(call(&policy, &key, &data, 94).is_err());
        assert!(call(&policy, &key, &data, 161).is_err());
        data["confirmed"] = json!(false);
        data["tool"] = json!("list_artifacts");
        assert!(call(&policy, &key, &data, 100).is_err());
        data["tool"] = json!("list_my_artifacts");
        assert!(call(&policy, &key, &data, 100).is_ok());
    }

    #[tokio::test]
    async fn reserve_exactly_once_even_for_concurrent_calls() {
        use aws_sdk_dynamodb::{
            Client, Config,
            config::{BehaviorVersion, Credentials, Region},
        };
        use axum::{Json, Router, body::Bytes, http::StatusCode, routing::post};
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(std::collections::HashSet::new()));
        let mock = Router::new().route(
            "/",
            post(move |body: Bytes| {
                let seen = seen.clone();
                async move {
                    let req: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(req["TableName"], "receipts");
                    assert_eq!(req["ConditionExpression"], "attribute_not_exists(id)");
                    assert_eq!(req["Item"]["ttl"]["N"], "700");
                    let id = req["Item"]["id"]["S"].as_str().unwrap().to_owned();
                    if seen.lock().unwrap().insert(id) {
                        (StatusCode::OK, Json(json!({})))
                    } else {
                        (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"__type":"ConditionalCheckFailedException"})),
                        )
                    }
                }
            }),
        );
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new("test", "example", None, None, "test"))
            .endpoint_url(format!("http://{}", socket.local_addr().unwrap()))
            .build();
        let task = tokio::spawn(async move { axum::serve(socket, mock).await.unwrap() });
        let db = Client::from_conf(cfg);
        let call = |id| consume(&db, "receipts", id, 100);
        let id = crate::model::random_hex();
        let second = crate::model::random_hex();
        let (a, b) = tokio::join!(call(&id), call(&id));
        assert_ne!(a.is_ok(), b.is_ok());
        assert!(call(&id).await.is_err());
        call(&second).await.unwrap();
        task.abort();
    }
}
