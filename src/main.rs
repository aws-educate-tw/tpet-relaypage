mod auth;
use tpet_relaypage::{catalog, model};
#[cfg(feature = "cloud")]
mod publish;
#[cfg(feature = "cloud")]
mod s3;
mod storage;
#[cfg(feature = "cloud")]
mod tools;
mod viewer;

use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, RawQuery, State},
    http::{HeaderMap, StatusCode as Status, header},
    middleware::map_response,
    response::Response,
    routing::{get, post, put},
};
use chrono::Utc;
use model::*;
use serde_json::{Value, json};
use std::{collections::HashMap, env, sync::Arc};
use storage::{Memory, Storage, sweep_all};
use subtle::ConstantTimeEq;

#[derive(Clone)]
struct App {
    origin: String,
    viewer_via_edge: Option<bool>,
    store: Arc<dyn Storage>,
    catalog: Option<Arc<dyn catalog::Catalog>>,
    publishers: Arc<HashMap<String, bool>>,
    public: bool,
    auth: auth::Auth,
    dev_reader: Option<String>,
}

fn token(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(String::from)
}

impl App {
    fn publisher(&self, headers: &HeaderMap) -> Result<(String, bool), Status> {
        let value = token(headers, "authorization").ok_or(Status::UNAUTHORIZED)?;
        let key = value
            .strip_prefix("Bearer ")
            .filter(|t| !t.is_empty())
            .ok_or(Status::UNAUTHORIZED)?;
        let fingerprint = digest(key.as_bytes());
        self.publishers
            .iter()
            .find(|(k, _)| bool::from(k.as_bytes().ct_eq(fingerprint.as_bytes())))
            .map(|(_, grant)| (digest(fingerprint.as_bytes()), self.public && *grant))
            .ok_or(Status::UNAUTHORIZED)
    }
}

async fn begin(
    State(app): State<App>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Ticket>, Status> {
    let (owner, public) = app.publisher(&headers)?;
    let request: Request = serde_json::from_slice(&body).map_err(|_| Status::BAD_REQUEST)?;
    if request.visibility == Visibility::Public && !public {
        return Err(Status::FORBIDDEN);
    }
    let (id, manifest) = request
        .prepare(owner, Utc::now().timestamp())
        .map_err(|_| Status::BAD_REQUEST)?;
    app.store
        .ticket(id, manifest)
        .await
        .map(Json)
        .map_err(|_| Status::SERVICE_UNAVAILABLE)
}

async fn upload_local(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Status, Status> {
    let token = token(&headers, "x-upload-token").ok_or(Status::FORBIDDEN)?;
    app.store
        .accept_local(&id, &token, body)
        .await
        .map_err(|_| Status::BAD_REQUEST)?;
    Ok(Status::NO_CONTENT)
}

async fn publish(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Status> {
    let (owner, public) = app.publisher(&headers)?;
    if !valid_id(&id) {
        return Err(Status::NOT_FOUND);
    }
    if expired(&id, Utc::now().timestamp()) {
        return Err(Status::GONE);
    }
    let stage = format!("stage/{id}");
    let live = format!("live/{id}");
    let success = || Json(json!({"id":id, "url":format!("{}/v/{id}",app.origin)}));
    let allowed =
        |m: &Manifest| m.owner == owner && (m.visibility == Visibility::Private || public);
    // A retried completion can recover a lost response without mutating live content.
    if let Some(done) = app
        .store
        .head(&live)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?
    {
        return if allowed(&done.manifest) {
            Ok(success())
        } else {
            Err(Status::FORBIDDEN)
        };
    }
    let object = app
        .store
        .head(&stage)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?
        .ok_or(Status::NOT_FOUND)?;
    let m = object.manifest;
    if !allowed(&m) {
        return Err(Status::FORBIDDEN);
    }
    let length = match m.kind {
        Kind::Html => m.size,
        Kind::Mp4 => m.size.min(4096),
    };
    let data = app
        .store
        .read(&stage, &object.etag, 0, length - 1)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    if !m.check_content(&data) {
        return Err(Status::UNPROCESSABLE_ENTITY);
    }
    if expired(&id, Utc::now().timestamp()) {
        return Err(Status::GONE);
    }
    app.store
        .copy(&stage, &live, &object.etag)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    // Unfinished uploads and failed stage removals also have a bucket lifecycle.
    if app.store.remove(&stage).await.is_err() {
        eprintln!("Temporary object cleanup deferred");
    }
    Ok(success())
}

async fn callback(
    State(app): State<App>,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    app.auth
        .callback(&headers, query.as_deref().unwrap_or(""))
        .await
}

async fn secure(mut response: Response) -> Response {
    let h = response.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        "private, no-store, max-age=0".parse().unwrap(),
    );
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    h.insert("x-frame-options", "DENY".parse().unwrap());
    h.insert(
        "cross-origin-resource-policy",
        "same-origin".parse().unwrap(),
    );
    h.insert("cross-origin-opener-policy", "same-origin".parse().unwrap());
    h.insert(
        "x-robots-tag",
        "noindex, nofollow, noarchive".parse().unwrap(),
    );
    h.insert(
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()".parse().unwrap(),
    );
    h.insert("content-security-policy", "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; img-src data:; media-src 'self'; frame-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'".parse().unwrap());
    response
}

fn router(app: App, local: bool) -> Router {
    let mut routes = Router::new()
        .route(
            "/v1/uploads",
            post(begin).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/v1/uploads/{id}/publish", post(publish))
        .route(
            "/callback",
            get(callback).layer(map_response(viewer::explain_status)),
        )
        .route(
            "/v/{id}",
            get(viewer::page).layer(map_response(viewer::explain_status)),
        )
        .route("/media/{id}", get(viewer::media));
    if local {
        routes = routes.route(
            "/local/{id}",
            put(upload_local).layer(DefaultBodyLimit::max(100 * MIB as usize)),
        );
    }
    routes.layer(map_response(secure)).with_state(app)
}

fn public_enabled() -> bool {
    env::var("RELAYPAGE_PUBLIC_ENABLED").as_deref() == Ok("true")
}

async fn local() -> Result<()> {
    let port: u16 = env::var("RELAYPAGE_PORT")
        .unwrap_or_else(|_| "8787".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let key = env::var("RELAYPAGE_TOKEN")?;
    ensure!(
        key.len() >= 32,
        "Use a random token of at least 32 characters"
    );
    let reader = env::var("RELAYPAGE_DEV_READER").ok();
    ensure!(
        reader.as_ref().is_none_or(|t| t.len() >= 32 && t != &key),
        "Use a distinct random local reader token"
    );
    let store = Arc::new(Memory::new(origin.clone()));
    let app = App {
        origin: origin.clone(),
        viewer_via_edge: None,
        store: store.clone(),
        catalog: None,
        auth: auth::Auth::from_env(&origin)?,
        publishers: Arc::new(HashMap::from([(digest(key.as_bytes()), true)])),
        public: public_enabled(),
        dev_reader: reader.map(|v| digest(v.as_bytes())),
    };
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            if sweep_all(store.as_ref(), None, Utc::now().timestamp())
                .await
                .is_err()
            {
                eprintln!("Local sweep incomplete");
            }
        }
    });
    eprintln!("Ephemeral development gateway on {origin}");
    axum::serve(listener, router(app, true)).await?;
    Ok(())
}

#[cfg(feature = "cloud")]
fn cloud_catalog(config: &aws_config::SdkConfig) -> Result<Option<Arc<dyn catalog::Catalog>>> {
    let table = match env::var("RELAYPAGE_TABLE") {
        Ok(table) => table,
        Err(env::VarError::NotPresent) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    ensure!(!table.is_empty(), "empty catalog name");
    Ok(Some(Arc::new(tpet_relaypage::dynamo::Dynamo {
        client: aws_sdk_dynamodb::Client::new(config),
        table,
    })))
}

#[cfg(feature = "cloud")]
async fn cloud() -> Result<()> {
    use lambda_runtime::{LambdaEvent, service_fn};
    let config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
    let store = Arc::new(s3::S3 {
        client: aws_sdk_s3::Client::new(&config),
        bucket: env::var("RELAYPAGE_BUCKET")?,
    });
    let catalog = cloud_catalog(&config)?;
    if env::var_os("RELAYPAGE_TOOLS").is_some() {
        return tools::run(&config, store, catalog).await;
    }
    if env::var("RELAYPAGE_CLEANUP").as_deref() == Ok("true") {
        return lambda_runtime::run(service_fn(move |_: LambdaEvent<Value>| {
            let store = store.clone();
            let catalog = catalog.clone();
            async move {
                let count = sweep_all(store.as_ref(), catalog.as_deref(), Utc::now().timestamp())
                    .await
                    .map_err(|_| std::io::Error::other("Retention batch incomplete"))?;
                eprintln!("Retired {count} objects");
                Ok::<_, std::io::Error>(count)
            }
        }))
        .await
        .map_err(|_| anyhow::anyhow!("Retention runtime failed"));
    }
    let origin = env::var("RELAYPAGE_URL")?;
    let app = App {
        auth: auth::Auth::from_env(&origin)?,
        origin,
        viewer_via_edge: env::var("RELAYPAGE_EDGE")
            .ok()
            .map(|s| s.parse())
            .transpose()?,
        store,
        catalog,
        dev_reader: None,
        publishers: Arc::new(serde_json::from_str(&env::var("RELAYPAGE_PUBLISHERS")?)?),
        public: public_enabled(),
    };
    lambda_http::run(router(app, false))
        .await
        .map_err(|_| anyhow::anyhow!("Gateway runtime failed"))
}

#[tokio::main]
async fn main() -> Result<()> {
    if env::var_os("AWS_LAMBDA_RUNTIME_API").is_some() {
        #[cfg(feature = "cloud")]
        return cloud().await;
        #[cfg(not(feature = "cloud"))]
        anyhow::bail!("Build with --features cloud");
    }
    local().await
}

#[cfg(test)]
mod tests;
