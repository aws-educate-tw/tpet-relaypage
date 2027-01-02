use crate::{
    model::*,
    storage::{Object, Storage, upload_seconds},
};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use aws_sdk_s3::{Client, presigning::PresigningConfig};
use axum::body::Bytes;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::time::Duration;

pub struct S3 {
    pub client: Client,
    pub bucket: String,
}

const TRACE: &str = "x-amzn-trace-id";

fn check_signed_headers(url: &str) -> Result<()> {
    let url = url::Url::parse(url)?;
    let mut lists = url
        .query_pairs()
        .filter(|(key, _)| key.eq_ignore_ascii_case("X-Amz-SignedHeaders"));
    let (_, names) = lists.next().context("missing signed headers")?;
    ensure!(
        lists.next().is_none()
            && !names.is_empty()
            && !names
                .split(';')
                .any(|name| name.eq_ignore_ascii_case(TRACE)),
        "unexpected upload signature requirements"
    );
    Ok(())
}

#[async_trait]
impl Storage for S3 {
    async fn ticket(&self, id: String, manifest: Manifest) -> Result<Ticket> {
        let lifetime = upload_seconds(&id, chrono::Utc::now().timestamp())?;
        let checksum = STANDARD.encode(hex::decode(&manifest.sha256)?);
        let signed = self
            .client
            .put_object()
            .bucket(&self.bucket)
            .key(format!("stage/{id}"))
            .metadata("manifest", STANDARD.encode(serde_json::to_vec(&manifest)?))
            .content_length(manifest.size as i64)
            .content_type("application/octet-stream")
            .if_none_match("*")
            .checksum_sha256(checksum)
            .presigned(PresigningConfig::expires_in(Duration::from_secs(
                lifetime as u64,
            ))?)
            .await?;
        // The SDK adds Lambda's recursion trace even to presigned requests.
        // It belongs to this invocation and must never leave in a client ticket.
        check_signed_headers(signed.uri())?;
        Ok(Ticket {
            id,
            upload_url: signed.uri().to_owned(),
            headers: signed
                .headers()
                .filter(|(name, _)| !name.eq_ignore_ascii_case(TRACE))
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        })
    }

    async fn head(&self, key: &str) -> Result<Option<Object>> {
        let response = match self
            .client
            .head_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await
        {
            Ok(o) => o,
            Err(e) if e.as_service_error().is_some_and(|e| e.is_not_found()) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let metadata = response
            .metadata()
            .and_then(|m| m.get("manifest"))
            .context("missing manifest")?;
        let manifest: Manifest = serde_json::from_slice(&STANDARD.decode(metadata)?)?;
        manifest.validate(
            response
                .content_length()
                .context("missing length")?
                .try_into()?,
        )?;
        Ok(Some(Object {
            manifest,
            etag: response.e_tag().context("missing etag")?.into(),
        }))
    }

    async fn read(&self, key: &str, etag: &str, start: u64, end: u64) -> Result<Bytes> {
        let response = self
            .client
            .get_object()
            .bucket(&self.bucket)
            .key(key)
            .if_match(etag)
            .range(format!("bytes={start}-{end}"))
            .send()
            .await?;
        ensure!(
            response.content_length() == Some((end - start + 1) as i64),
            "unexpected length"
        );
        Ok(response.body.collect().await?.into_bytes())
    }

    async fn copy(&self, from: &str, to: &str, etag: &str) -> Result<()> {
        let request = self
            .client
            .copy_object()
            .bucket(&self.bucket)
            .key(to)
            .copy_source(format!("{}/{from}", self.bucket))
            .copy_source_if_match(etag);
        // An archive retry always copies the very same immutable source.
        let request = if to.starts_with("live/") {
            request.if_none_match("*")
        } else {
            request
        };
        request.send().await?;
        Ok(())
    }

    async fn remove(&self, key: &str) -> Result<()> {
        self.client
            .delete_object()
            .bucket(&self.bucket)
            .key(key)
            .send()
            .await?;
        Ok(())
    }

    async fn oldest(&self) -> Result<Vec<String>> {
        let page = self
            .client
            .list_objects_v2()
            .bucket(&self.bucket)
            .prefix("live/")
            .max_keys(100)
            .send()
            .await?;
        Ok(page
            .contents()
            .iter()
            .filter_map(|o| o.key().map(String::from))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};

    #[test]
    fn refuse_signed_trace_or_ambiguous_header_list() {
        for query in [
            "other=example",
            "X-Amz-SignedHeaders=",
            "X-Amz-SignedHeaders=host%3BX-Amzn-Trace-Id",
            "X-Amz-SignedHeaders=host&X-Amz-SignedHeaders=host",
        ] {
            assert!(check_signed_headers(&format!("https://example.org/?{query}")).is_err());
        }
    }

    #[test]
    fn lambda_upload_contract() {
        // Run the SDK in a separate process so parallel tests never share environment changes.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "s3::tests::upload_is_bound_to_the_manifest_size_and_checksum",
            ])
            .env("AWS_LAMBDA_FUNCTION_NAME", "example")
            .env("_X_AMZN_TRACE_ID", "Root=synthetic")
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && report.contains("1 passed"),
            "{report}"
        );
    }

    #[tokio::test]
    async fn upload_is_bound_to_the_manifest_size_and_checksum() {
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new("us-east-1"))
            .credentials_provider(Credentials::new("example", "example", None, None, "test"))
            .build();
        let store = S3 {
            client: Client::from_conf(config),
            bucket: "example-bucket".into(),
        };
        let manifest = Manifest {
            kind: Kind::Html,
            size: 5,
            owner: "example".into(),
            visibility: Visibility::Private,
            sha256: digest(b"hello"),
        };
        let id = format!("{NEVER}a{}", random_hex());
        let ticket = store.ticket(id.clone(), manifest).await.unwrap();
        assert!(!ticket.headers.contains_key("x-amzn-trace-id"));
        assert!(ticket.headers.keys().all(|k| matches!(
            k.as_str(),
            "content-length" | "content-type" | "host" | "if-none-match"
        ) || k.starts_with("x-amz-")));
        let url = url::Url::parse(&ticket.upload_url).unwrap();
        assert_eq!(url.path(), format!("/stage/{id}"));
        let params = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(params["X-Amz-Expires"], "300");
        for name in [
            "content-length",
            "if-none-match",
            "x-amz-checksum-sha256",
            "x-amz-meta-manifest",
        ] {
            assert!(
                params["X-Amz-SignedHeaders"].split(';').any(|h| h == name),
                "{name}"
            );
            assert!(ticket.headers.contains_key(name), "{name}");
        }
    }
}
