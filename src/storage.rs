use crate::{
    catalog::{Catalog, Record, managed_id},
    model::*,
};
use anyhow::{Result, bail, ensure};
use async_trait::async_trait;
use axum::body::Bytes;
use chrono::Utc;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
};

#[derive(Clone)]
pub struct Object {
    pub manifest: Manifest,
    pub etag: String,
}

#[async_trait]
pub trait Storage: Send + Sync {
    async fn ticket(&self, id: String, manifest: Manifest) -> Result<Ticket>;
    async fn head(&self, key: &str) -> Result<Option<Object>>;
    async fn read(&self, key: &str, etag: &str, start: u64, end: u64) -> Result<Bytes>;
    async fn copy(&self, from: &str, to: &str, etag: &str) -> Result<()>;
    async fn remove(&self, key: &str) -> Result<()>;
    async fn oldest(&self) -> Result<Vec<String>>;

    async fn accept_local(&self, _: &str, _: &str, _: Bytes) -> Result<()> {
        bail!("local uploads disabled")
    }
}

async fn retire(storage: &dyn Storage, id: &str) -> Result<()> {
    let live = format!("live/{id}");
    if id.as_bytes()[10] == b'a'
        && let Some(object) = storage.head(&live).await?
    {
        storage
            .copy(&live, &format!("archive/{id}"), &object.etag)
            .await?;
    }
    // Keep the live key on any partial failure. It stays unreadable and
    // doubles as the durable work item for the next sweep.
    storage.remove(&format!("stage/{id}")).await?;
    storage.remove(&live).await
}

pub async fn sweep(storage: &dyn Storage, now: i64) -> Result<usize> {
    let mut completed = 0;
    let mut failures = 0;
    for key in storage.oldest().await? {
        let Some(id) = key.strip_prefix("live/").filter(|v| valid_id(v)) else {
            continue;
        };
        if !expired(id, now) {
            break;
        }
        if retire(storage, id).await.is_ok() {
            completed += 1;
        } else {
            failures += 1;
        }
    }
    ensure!(failures == 0, "retention batch incomplete");
    Ok(completed)
}

async fn retire_managed(
    store: &dyn Storage,
    db: &dyn Catalog,
    mut row: Record,
    now: i64,
) -> Result<()> {
    ensure!(managed_id(&row.id), "invalid catalog key");
    row.claim(now)?;
    db.save(&row).await?;
    let live = format!("live/{}", row.id);
    if matches!(row.on_expire, Retention::Archive) && !row.archive_copied {
        let Some(object) = store.head(&live).await? else {
            bail!("missing archive source");
        };
        ensure!(object.manifest == row.manifest, "changed source");
        store
            .copy(&live, &format!("archive/{}", row.id), &object.etag)
            .await?;
        row.archive_copied = true;
        row.revision += 1;
        db.save(&row).await?;
    }
    store.remove(&format!("stage/{}", row.id)).await?;
    store.remove(&live).await?;
    row.finish(now)?;
    db.save(&row).await
}

pub async fn sweep_all(store: &dyn Storage, db: Option<&dyn Catalog>, now: i64) -> Result<usize> {
    // Both queues can make progress even if one has a failed item.
    let legacy = sweep(store, now).await;
    let Some(db) = db else { return legacy };
    let mut completed = 0;
    let mut failed = false;
    for row in db.due(now).await? {
        if retire_managed(store, db, row, now).await.is_ok() {
            completed += 1;
        } else {
            failed = true;
        }
    }
    ensure!(!failed, "managed retirement incomplete");
    Ok(legacy? + completed)
}

pub fn upload_seconds(id: &str, now: i64) -> Result<i64> {
    if managed_id(id) {
        return Ok(300);
    }
    ensure!(valid_id(id), "invalid id");
    let remaining = id[..10].parse::<i64>()? - now;
    ensure!(remaining > 0, "expired upload");
    Ok(remaining.min(300))
}

// Ephemeral storage for loopback development and contract tests only.
pub struct Memory {
    pub origin: String,
    pending: Mutex<HashMap<String, (i64, String, Manifest)>>,
    objects: Mutex<BTreeMap<String, (Object, Bytes)>>,
}

impl Memory {
    pub fn new(origin: String) -> Self {
        Self {
            origin,
            pending: Mutex::default(),
            objects: Mutex::default(),
        }
    }
}

#[async_trait]
impl Storage for Memory {
    async fn ticket(&self, id: String, manifest: Manifest) -> Result<Ticket> {
        let token = random_hex();
        let now = Utc::now().timestamp();
        let mut pending = self.pending.lock().unwrap();
        pending.retain(|_, (until, _, _)| *until > now);
        pending.insert(
            id.clone(),
            (now + upload_seconds(&id, now)?, token.clone(), manifest),
        );
        Ok(Ticket {
            upload_url: format!("{}/local/{id}", self.origin),
            id,
            headers: HashMap::from([("x-upload-token".into(), token)]),
        })
    }

    async fn accept_local(&self, id: &str, token: &str, body: Bytes) -> Result<()> {
        let mut pending = self.pending.lock().unwrap();
        let Some((until, expected, manifest)) = pending.get(id) else {
            bail!("no ticket")
        };
        ensure!(
            token == expected && *until > Utc::now().timestamp(),
            "invalid ticket"
        );
        manifest.validate(body.len() as u64)?;
        let etag = digest(&body);
        ensure!(manifest.sha256 == etag, "invalid digest");
        let object = Object {
            manifest: manifest.clone(),
            etag,
        };
        self.objects
            .lock()
            .unwrap()
            .insert(format!("stage/{id}"), (object, body));
        pending.remove(id);
        Ok(())
    }

    async fn head(&self, key: &str) -> Result<Option<Object>> {
        Ok(self
            .objects
            .lock()
            .unwrap()
            .get(key)
            .map(|(obj, _)| obj.clone()))
    }

    async fn read(&self, key: &str, etag: &str, start: u64, end: u64) -> Result<Bytes> {
        let objects = self.objects.lock().unwrap();
        let Some((obj, bytes)) = objects.get(key) else {
            bail!("missing object")
        };
        ensure!(
            etag == obj.etag && start <= end && end < bytes.len() as u64,
            "invalid read"
        );
        Ok(bytes.slice(start as usize..=end as usize))
    }

    async fn copy(&self, from: &str, to: &str, etag: &str) -> Result<()> {
        let mut objects = self.objects.lock().unwrap();
        let Some((obj, bytes)) = objects.get(from).cloned() else {
            bail!("missing source")
        };
        ensure!(obj.etag == etag, "changed object");
        let existing = objects.entry(to.into()).or_insert((obj, bytes));
        ensure!(existing.0.etag == etag, "different destination");
        Ok(())
    }

    async fn remove(&self, key: &str) -> Result<()> {
        self.objects.lock().unwrap().remove(key);
        Ok(())
    }

    async fn oldest(&self) -> Result<Vec<String>> {
        Ok(self
            .objects
            .lock()
            .unwrap()
            .keys()
            .filter(|k| k.starts_with("live/"))
            .take(100)
            .cloned()
            .collect())
    }
}
