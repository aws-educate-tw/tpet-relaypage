use anyhow::{Result, ensure};
use chrono::{SecondsFormat, Utc};
use serde_json::{Value, json};
use std::sync::Mutex;
use tpet_relaypage::catalog::Page;
use tpet_relaypage::{
    catalog::{Catalog, Record},
    manage::manage,
    model::random_hex,
    proof::Verified,
};

pub(crate) const BASE: &str = "https://viewer.example.org";

#[derive(Default)]
pub(crate) struct Db(pub(crate) Mutex<Option<Record>>);

#[async_trait::async_trait]
impl Catalog for Db {
    async fn get(&self, id: &str) -> Result<Option<Record>> {
        Ok(self.0.lock().unwrap().clone().filter(|r| r.id == id))
    }

    async fn save(&self, row: &Record) -> Result<()> {
        let mut old = self.0.lock().unwrap();
        ensure!(
            old.as_ref().map_or(0, |r| r.revision) + 1 == row.revision,
            "stale"
        );
        *old = Some(row.clone());
        Ok(())
    }

    async fn list(&self, owner: Option<&str>, cursor: Option<&str>) -> Result<Page> {
        let mut items: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .clone()
            .filter(|r| owner.is_none_or(|o| o == r.owner))
            .into_iter()
            .collect();
        let mixed = cursor == Some("mixed");
        if mixed && let Some(mut old) = items.first().cloned() {
            old.source.issuer = "previous".into();
            old.id = format!("9999999999m{}", random_hex());
            items.insert(0, old);
        }
        Ok(Page {
            items,
            cursor: mixed.then(|| "next".into()),
        })
    }

    async fn due(&self, _: i64) -> Result<Vec<Record>> {
        unreachable!()
    }
}

pub(crate) fn verified(tool: &str, args: Value) -> Verified {
    Verified {
        owner: "author".into(),
        source: serde_json::from_value(json!({
            "issuer":"example","client_id":"app","agent":"bot","workspace":"TTEAM",
            "user":"UAUTHOR","channel":"CTEST","thread":"1.000000","message":"2.000000"
        }))
        .unwrap(),
        admin: false,
        public: false,
        request_id: random_hex(),
        tool: tool.into(),
        args,
    }
}

fn fixture() -> (String, Db) {
    let id = format!("9999999999m{}", random_hex());
    let v = verified("get_artifact", json!({}));
    let row: Record = serde_json::from_value(json!({
        "id":id,"owner":v.owner,"created":10,"revision":2,"status":"active","source":v.source,
        "manifest":{"kind":"html","visibility":"public","owner":"opaque",
            "size":1,"sha256":"a".repeat(64)},"title":"One","on_expire":"archive","changes":[]
    }))
    .unwrap();
    (id, Db(Mutex::new(Some(row))))
}

#[tokio::test]
async fn management_is_scoped_to_authenticated_issuer_and_owner() {
    let (id, db) = fixture();
    let mut v = verified("get_artifact", json!({"id":id}));
    let call = async |v: &Verified| manage(v, &db, BASE).await;
    let item = call(&v).await.unwrap();
    assert_eq!(item["source"]["user"], "UAUTHOR");
    assert_eq!(item["owner"], "author");
    assert_eq!(item["url"], format!("{BASE}/v/{id}"));
    assert!(item.get("manifest").is_none());
    v.owner = "another".into();
    assert!(call(&v).await.is_err());
    v.admin = true;
    assert!(call(&v).await.is_ok());
    v.source.issuer = "elsewhere".into();
    assert!(call(&v).await.is_err());
    v.source.issuer = "example".into();
    v.tool = "list_my_artifacts".into();
    v.args = json!({});
    assert_eq!(call(&v).await.unwrap()["items"], json!([]));
    v.tool = "list_artifacts".into();
    assert_eq!(call(&v).await.unwrap()["items"][0]["id"], id);
    v.admin = false;
    assert!(call(&v).await.is_err());
    v.tool = "list_my_artifacts".into();
    v.args = json!({"owner":"author"});
    assert!(call(&v).await.is_err());
}

#[tokio::test]
async fn edit_requires_exact_revision_and_cannot_reopen_a_revocation() {
    let (id, db) = fixture();
    let mut v = verified("update_expiration", json!({"id":id,"revision":2}));
    let call = async |v: &Verified| manage(v, &db, BASE).await;
    assert!(call(&v).await.is_err());
    let end = (Utc::now() + chrono::Duration::hours(1)).to_rfc3339_opts(SecondsFormat::Secs, true);
    v.args["expires_at"] = json!(end);
    assert!(call(&v).await.is_err());
    v.public = true;
    let item = call(&v).await.unwrap();
    assert_eq!(item["revision"], 3);
    assert_eq!(item["expires_at"], end);
    assert!(call(&v).await.is_err());
    v.args = json!({"id":id,"revision":3,"expires_at":null});
    assert!(call(&v).await.unwrap()["expires_at"].is_null());
    v.tool = "revoke_artifact".into();
    v.args = json!({"id":id,"revision":4});
    v.owner = "moderator".into();
    assert!(call(&v).await.is_err());
    v.admin = true;
    v.public = false;
    let item = call(&v).await.unwrap();
    assert!(item.get("url").is_none());
    assert_eq!(item["changes"][2]["actor"], "moderator");
    assert_eq!(item["on_expire"], "delete");
    v.tool = "update_expiration".into();
    v.public = true;
    v.args = json!({"id":id,"revision":5,"expires_at":null});
    assert!(call(&v).await.is_err());
}

#[tokio::test]
async fn lists_skip_foreign_issuers_and_keep_the_next_cursor() {
    let (id, db) = fixture();
    for tool in ["list_my_artifacts", "list_artifacts"] {
        let mut v = verified(tool, json!({"cursor":"mixed"}));
        v.admin = tool == "list_artifacts";
        let page = manage(&v, &db, BASE).await.unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["id"], id);
        assert_eq!(page["cursor"], "next");
        v.source.issuer = "unrelated".into();
        let empty = manage(&v, &db, BASE).await.unwrap();
        assert_eq!(empty["items"], json!([]));
        assert_eq!(empty["cursor"], "next");
    }
}

#[tokio::test]
async fn legacy_lookup_is_admin_only_read_only_and_never_attributes_a_person() {
    let app = super::app();
    let db = Db::default();
    let store = app.store.as_ref();
    let bytes = b"<main>Demo</main>";
    let id = super::upload(&app, "editor", bytes, json!({"kind":"html"})).await;
    let url = format!("{BASE}/v/{id}");
    let call = |v| crate::tools::lookup(v, store, &db, BASE);
    let admin = |value: &str| Verified {
        admin: true,
        ..verified("get_artifact", json!({"id":value}))
    };
    assert!(call(admin(&id)).await.is_err()); // Staging keys are not visible.
    let _ = super::finish(&app, "editor", &id).await.unwrap();
    assert!(
        call(verified("get_artifact", json!({"id":id})))
            .await
            .is_err()
    );
    let item = call(admin(&id)).await.unwrap();
    assert_eq!(item, call(admin(&url)).await.unwrap());
    assert_eq!(item["owner"], "unknown");
    assert_eq!(item["visibility"], "private");
    assert_eq!(item["url"], url);
    assert_eq!(item["read_only"], true);
    assert!(item["expires_at"].is_null());
    for key in ["source", "revision", "manifest", "sha256", "changes"] {
        assert!(item.get(key).is_none());
    }
    for tool in ["revoke_artifact", "update_expiration"] {
        let mut v = admin(&id);
        v.tool = tool.into();
        v.args = json!({"id":id,"revision":1});
        if tool == "update_expiration" {
            v.args["expires_at"] = Value::Null;
        }
        assert!(manage(&v, &db, BASE).await.is_err());
    }
    let expired = format!("0000000001d{}", random_hex());
    store
        .copy(
            &format!("live/{id}"),
            &format!("live/{expired}"),
            &crate::digest(bytes),
        )
        .await
        .unwrap();
    let item = call(admin(&expired)).await.unwrap();
    assert_eq!(item["expires_at"], "1970-01-01T00:00:01Z");
    assert_eq!(item["status"], "expired");
    assert_eq!(item["on_expire"], "delete");
    assert!(item.get("url").is_none());
}

#[tokio::test]
async fn exact_viewer_links_keep_managed_authorization_and_reject_other_paths() {
    let app = super::app();
    let (id, db) = fixture();
    let url = format!("{BASE}/v/{id}");
    let call = |v| crate::tools::lookup(v, app.store.as_ref(), &db, BASE);
    let get = |value: &str| verified("get_artifact", json!({"id":value}));
    assert_eq!(
        call(get(&url)).await.unwrap(),
        call(get(&id)).await.unwrap()
    );
    let mut other = get(&url);
    other.owner = "another".into();
    assert!(call(other).await.is_err());
    for value in [
        format!("{url}?query"),
        format!("{url}#fragment"),
        format!("{BASE}.elsewhere.example/v/{id}"),
        format!("{BASE}/other/../v/{id}"),
        format!("{BASE}/media/{id}"),
        format!("{BASE}/v/%39{}", &id[1..]),
        format!("{url}/"),
        format!("/v/{id}"),
    ] {
        assert!(call(get(&value)).await.is_err());
    }
    assert!(
        call(verified("get_artifact", json!({"id":id,"extra":true})))
            .await
            .is_err()
    );
}
