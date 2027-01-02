use super::*;
use crate::storage::Memory;
use crate::tests::management::{BASE, Db, verified};
const MP4: &[u8] = b"\0\0\0\x10ftypisom\0\0\0\0";
#[tokio::test]
async fn html_defaults_private_and_keeps_requester_out_of_storage() {
    let args = json!({"title":"Demo","html":"<p>hello</p>"});
    let mut v = verified("publish_html", args.clone());
    let (mut row, html) = prepare(&v).unwrap();
    assert_eq!(row.manifest.visibility, Visibility::Private);
    assert_eq!(row.manifest.sha256, digest(b"<p>hello</p>"));
    assert_eq!(row.owner, v.owner);
    assert_ne!(row.manifest.owner, row.owner);
    assert!(managed_id(&row.id));
    let db = Db::default();
    db.save(&row).await.unwrap();
    let store = Memory::new(BASE.into());
    let t = store
        .ticket(row.id.clone(), row.manifest.clone())
        .await
        .unwrap();
    store
        .accept_local(&row.id, &t.headers["x-upload-token"], html.unwrap().into())
        .await
        .unwrap();
    activate(&v.owner, &mut row, &store, &db).await.unwrap();
    assert_eq!(row.status, Status::Active);
    assert_eq!(row.changes[0].actor, v.owner);
    for (k, value) in [
        ("title", json!(" ")),
        ("title", json!("x\ny")),
        ("html", json!("\0")),
        ("size", json!(3)),
        ("owner", json!("other")),
        ("visibility", json!("public")),
        ("on_expire", json!("delete")),
        ("expires_at", json!("2000-01-01T00:00:00Z")),
    ] {
        v.args = args.clone();
        v.args[k] = value;
        assert!(prepare(&v).is_err());
    }
}

async fn video(bytes: &'static [u8]) -> (Memory, Db, Verified, String) {
    let store = Memory::new(BASE.into());
    let db = Db::default();
    let mut v = verified(
        "begin_video",
        json!({"title":"Movie","visibility":"public",
        "size":bytes.len(),"sha256":digest(bytes)}),
    );
    assert!(dispatch(&v, &store, &db, BASE).await.is_err());
    v.public = true;
    let ticket = dispatch(&v, &store, &db, BASE).await.unwrap();
    let id = ticket["upload_id"].as_str().unwrap().to_string();
    assert!(ticket["upload_url"].is_string() && ticket.get("url").is_none());
    let token = ticket["headers"]["x-upload-token"].as_str().unwrap();
    store.accept_local(&id, token, bytes.into()).await.unwrap();
    let mut v = verified("publish_video", json!({"upload_id":id}));
    v.public = true;
    (store, db, v, id)
}

#[tokio::test]
async fn video_checks_exact_source_owner_and_public_grant_again() {
    let (store, db, mut v, id) = video(MP4).await;
    let finish = async |v: &Verified| dispatch(v, &store, &db, BASE).await;
    v.source.message = "3.000000".into();
    assert!(finish(&v).await.is_err());
    v.source.message = "2.000000".into();
    v.owner = "other".into();
    v.admin = true;
    assert!(finish(&v).await.is_err());
    v.owner = "author".into();
    v.public = false;
    assert!(finish(&v).await.is_err());
    assert!(store.oldest().await.unwrap().is_empty());
    v.public = true;
    let result = finish(&v).await.unwrap();
    assert_eq!(result["url"], format!("{BASE}/v/{id}"));
    assert!(result.get("headers").is_none() && result.get("upload_url").is_none());
    assert_eq!(db.get(&id).await.unwrap().unwrap().revision, 2);
    assert!(finish(&v).await.is_err());
}

#[tokio::test]
async fn reject_malformed_video_or_closed_uploads_before_copy() {
    for bytes in [MP4, b"not an MP4"] {
        let (store, db, v, _) = video(bytes).await;
        if bytes == MP4 {
            db.0.lock().unwrap().as_mut().unwrap().created -= 600;
        }
        assert!(dispatch(&v, &store, &db, BASE).await.is_err());
        assert!(store.oldest().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn reject_expired_or_mismatched_video_before_copy() {
    let (store, db, v, _) = video(MP4).await;
    db.0.lock().unwrap().as_mut().unwrap().expires_at = Some(Utc::now().timestamp());
    assert!(dispatch(&v, &store, &db, BASE).await.is_err());
    {
        let mut slot = db.0.lock().unwrap();
        let row = slot.as_mut().unwrap();
        row.expires_at = None;
        row.manifest.sha256 = digest(b"different");
    }
    assert!(dispatch(&v, &store, &db, BASE).await.is_err());
    assert!(store.oldest().await.unwrap().is_empty());
}
