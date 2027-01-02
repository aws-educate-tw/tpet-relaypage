use super::*;
use catalog::{Catalog, Edit, Page, Record, Status as State};
use chrono::DateTime;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

struct Db {
    row: Mutex<Record>,
    interrupt: AtomicBool,
}

#[async_trait::async_trait]
impl Catalog for Db {
    async fn get(&self, id: &str) -> Result<Option<Record>> {
        let row = self.row.lock().unwrap();
        Ok((row.id == id).then(|| row.clone()))
    }

    async fn save(&self, row: &Record) -> Result<()> {
        let mut old = self.row.lock().unwrap();
        ensure!(old.revision + 1 == row.revision, "stale");
        if row.status == State::Retired && self.interrupt.swap(false, Ordering::SeqCst) {
            anyhow::bail!("interrupted after deletion");
        }
        *old = row.clone();
        Ok(())
    }

    async fn list(&self, _: Option<&str>, _: Option<&str>) -> Result<Page> {
        unreachable!()
    }

    async fn due(&self, now: i64) -> Result<Vec<Record>> {
        let row = self.row.lock().unwrap();
        Ok(if row.due().is_some_and(|t| t <= now) {
            vec![row.clone()]
        } else {
            vec![]
        })
    }
}

async fn fixture(video: bool) -> (App, Arc<Db>, String) {
    let mut app = app();
    let (kind, visibility, bytes): (_, _, &[u8]) = if video {
        ("mp4", "private", b"\0\0\0\x10ftypisom\0\0\0\0")
    } else {
        ("html", "public", b"<p>Meadow</p>")
    };
    let id = format!("9999999999m{}", random_hex());
    let row: Record = serde_json::from_value(json!({
        "id":id, "owner":"alice", "created":10, "revision":2, "status":"active",
        "source":{"issuer":"pool","client_id":"app","agent":"bot","workspace":"team",
                  "user":"user","channel":"room","thread":"1","message":"2"},
        "manifest":{"kind":kind,"visibility":visibility,"owner":"opaque",
                    "size":bytes.len(),"sha256":digest(bytes)},
        "title":"Test", "on_expire":"archive", "changes":[]
    }))
    .unwrap();
    let t = app
        .store
        .ticket(id.clone(), row.manifest.clone())
        .await
        .unwrap();
    app.store
        .accept_local(
            &id,
            &t.headers["x-upload-token"],
            Bytes::copy_from_slice(bytes),
        )
        .await
        .unwrap();
    app.store
        .copy(
            &format!("stage/{id}"),
            &format!("live/{id}"),
            &digest(bytes),
        )
        .await
        .unwrap();
    let db = Arc::new(Db {
        row: Mutex::new(row),
        interrupt: AtomicBool::new(false),
    });
    app.catalog = Some(db.clone());
    (app, db, id)
}

async fn head(app: &App, path: &str) -> Status {
    let req = HttpRequest::head(path)
        .header("cookie", "relaypage-dev=reader")
        .body(Body::empty())
        .unwrap();
    router(app.clone(), false)
        .oneshot(req)
        .await
        .unwrap()
        .status()
}

async fn exists(app: &App, prefix: &str, id: &str) -> bool {
    let key = format!("{prefix}/{id}");
    app.store.head(&key).await.unwrap().is_some()
}

#[tokio::test]
async fn managed_pages_require_matching_records_and_enforce_current_expiry() {
    let (mut app, db, id) = fixture(false).await;
    let path = format!("/v/{id}");
    let show = || read(&app, &path, false, None);
    assert_eq!(show().await.0, Status::OK);
    assert_eq!(
        finish(&app, "publisher", &id).await.unwrap_err(),
        Status::NOT_FOUND
    );
    let now = Utc::now().timestamp();
    let end = now + 3600;
    let deadline = DateTime::from_timestamp(end, 0)
        .unwrap()
        .format("Expires %Y-%m-%d %H:%M:%S UTC")
        .to_string();
    let edit = Edit::Deadline(Some(end), Retention::Archive);
    db.row
        .lock()
        .unwrap()
        .change("alice", false, 2, now, edit)
        .unwrap();
    let (_, _, body) = show().await;
    assert!(std::str::from_utf8(&body).unwrap().contains(&deadline));
    db.row.lock().unwrap().expires_at = Some(now);
    assert_eq!(show().await.0, Status::GONE);
    assert_eq!(head(&app, &path).await, Status::GONE);
    db.row.lock().unwrap().expires_at = None;
    app.public = false;
    assert_eq!(read(&app, &path, false, None).await.0, Status::NOT_FOUND);
    app.public = true;
    let show = || read(&app, &path, false, None);
    db.row.lock().unwrap().manifest.visibility = Visibility::Private;
    assert_eq!(show().await.0, Status::SERVICE_UNAVAILABLE);
    db.row.lock().unwrap().status = State::Pending;
    assert_eq!(show().await.0, Status::NOT_FOUND);
    db.row.lock().unwrap().id = "other".into();
    assert_eq!(show().await.0, Status::NOT_FOUND);
    app.catalog = None;
    assert_eq!(
        read(&app, &path, false, None).await.0,
        Status::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn managed_video_rechecks_grants_and_revocation_per_request() {
    let (app, db, id) = fixture(true).await;
    let path = format!("/media/{id}");
    let range = |reader| read(&app, &path, reader, Some("bytes=4-7"));
    assert_eq!(range(false).await.0, Status::FORBIDDEN);
    assert_eq!(range(true).await.2, "ftyp");
    assert_eq!(head(&app, &path).await, Status::OK);
    let now = Utc::now().timestamp();
    db.row.lock().unwrap().expires_at = Some(now);
    assert_eq!(range(true).await.0, Status::GONE);
    db.row.lock().unwrap().expires_at = None;
    db.row
        .lock()
        .unwrap()
        .change("alice", false, 2, now, Edit::Revoke)
        .unwrap();
    assert_eq!(range(true).await.0, Status::GONE);
    assert_eq!(head(&app, &path).await, Status::GONE);
    assert_eq!(
        read(&app, &format!("/v/{id}"), true, None).await.0,
        Status::GONE
    );
    assert_eq!(sweep_all(&*app.store, Some(&*db), now).await.unwrap(), 1);
    for prefix in ["stage", "live", "archive"] {
        assert!(!exists(&app, prefix, &id).await);
    }
}

#[tokio::test]
async fn stale_claims_fail_and_an_interrupted_archive_resumes_after_deletion() {
    let (app, db, id) = fixture(false).await;
    let mut row = db.get(&id).await.unwrap().unwrap();
    let now = Utc::now().timestamp();
    row.expires_at = Some(now);
    db.row.lock().unwrap().revision += 1;
    row.claim(now).unwrap();
    assert!(db.save(&row).await.is_err());
    db.row.lock().unwrap().expires_at = Some(now);
    db.interrupt.store(true, Ordering::SeqCst);
    let sweep = || sweep_all(&*app.store, Some(&*db), now);
    assert!(sweep().await.is_err());
    let interrupted = db.get(&id).await.unwrap().unwrap();
    assert_eq!(interrupted.status, State::Retiring);
    assert!(interrupted.archive_copied && interrupted.ttl().is_none());
    for prefix in ["live", "stage"] {
        assert!(!exists(&app, prefix, &id).await);
    }
    assert_eq!(sweep().await.unwrap(), 1);
    assert_eq!(sweep().await.unwrap(), 0);
    assert!(exists(&app, "archive", &id).await);
    assert_eq!(db.row.lock().unwrap().status, State::Retired);
}
