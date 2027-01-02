use super::*;
use crate::storage::sweep;
mod managed;
#[cfg(feature = "cloud")]
pub(crate) mod management;
use axum::{body::Body, http::Request as HttpRequest};
use http_body_util::BodyExt;
use tower::ServiceExt;

fn app() -> App {
    App {
        origin: "https://viewer.example.org".into(),
        viewer_via_edge: None,
        store: Arc::new(Memory::new("https://viewer.example.org".into())),
        catalog: None,
        publishers: Arc::new(HashMap::from([
            (digest(b"editor"), false),
            (digest(b"publisher"), true),
        ])),
        public: true,
        auth: auth::Auth::default(),
        dev_reader: Some(digest(b"reader")),
    }
}

fn bearer(key: &str) -> HeaderMap {
    HeaderMap::from_iter([(
        header::AUTHORIZATION,
        format!("Bearer {key}").parse().unwrap(),
    )])
}

async fn start(app: &App, key: &str, bytes: &[u8], mut request: Value) -> Result<Ticket, Status> {
    request["size"] = bytes.len().into();
    request["sha256"] = digest(bytes).into();
    begin(
        State(app.clone()),
        bearer(key),
        Bytes::from(request.to_string()),
    )
    .await
    .map(|t| t.0)
}

async fn upload(app: &App, key: &str, bytes: &[u8], request: Value) -> String {
    let ticket = start(app, key, bytes, request).await.unwrap();
    app.store
        .accept_local(
            &ticket.id,
            &ticket.headers["x-upload-token"],
            Bytes::copy_from_slice(bytes),
        )
        .await
        .unwrap();
    ticket.id
}

async fn finish(app: &App, key: &str, id: &str) -> Result<Json<Value>, Status> {
    publish(State(app.clone()), Path(id.into()), bearer(key)).await
}

async fn read(
    app: &App,
    path: &str,
    reader: bool,
    range: Option<&str>,
) -> (Status, HeaderMap, Bytes) {
    let mut request = HttpRequest::get(path);
    if reader {
        request = request.header("cookie", "relaypage-dev=reader");
    }
    if let Some(range) = range {
        request = request.header("range", range);
    }
    let response = router(app.clone(), false)
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    assert!(
        parts.headers["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    (
        parts.status,
        parts.headers,
        body.collect().await.unwrap().to_bytes(),
    )
}

#[tokio::test]
async fn old_viewer_links_redirect_before_login_and_edge_requests_still_check_access() {
    let mut app = app();
    app.viewer_via_edge = Some(true);
    let private = upload(&app, "editor", b"private", json!({"kind":"html"})).await;
    let _ = finish(&app, "editor", &private).await.unwrap();
    let public = upload(
        &app,
        "publisher",
        b"public",
        json!({"kind":"html","visibility":"public"}),
    )
    .await;
    let _ = finish(&app, "publisher", &public).await.unwrap();
    for (id, expected) in [(&private, Status::FORBIDDEN), (&public, Status::OK)] {
        let path = format!("/v/{id}");
        let (status, headers, body) = read(&app, &path, false, None).await;
        assert_eq!(status, Status::SEE_OTHER);
        assert_eq!(headers["location"], format!("{}{path}", app.origin));
        assert!(!headers.contains_key("set-cookie") && body.is_empty());

        for marker in ["wrong", "1"] {
            let request = HttpRequest::get(format!("{path}?state=discard"))
                .header("host", "other.example.org")
                .header("x-relaypage-edge", marker)
                .body(Body::empty())
                .unwrap();
            let response = router(app.clone(), false).oneshot(request).await.unwrap();
            if marker == "1" {
                assert_eq!(response.status(), expected);
            } else {
                assert_eq!(response.status(), Status::SEE_OTHER);
                assert_eq!(
                    response.headers()["location"],
                    format!("{}{path}", app.origin)
                );
            }
        }
    }
    assert_eq!(
        read(&app, "/v/invalid", false, None).await.0,
        Status::NOT_FOUND
    );
    let expired = format!("/v/1000000000d{}", "a".repeat(32));
    assert_eq!(read(&app, &expired, false, None).await.0, Status::GONE);
    assert_eq!(
        read(&app, &format!("/media/{private}"), false, None)
            .await
            .0,
        Status::FORBIDDEN
    );
    // During staging and rollback, new links must start login on the API host.
    app.viewer_via_edge = Some(false);
    let path = format!("/v/{private}");
    assert_eq!(read(&app, &path, false, None).await.0, Status::FORBIDDEN);
    let req = HttpRequest::get(&path)
        .header("x-relaypage-edge", "1")
        .body(Body::empty())
        .unwrap();
    let response = router(app.clone(), false).oneshot(req).await.unwrap();
    assert_eq!(response.status(), Status::SEE_OTHER);
    assert_eq!(
        response.headers()["location"],
        format!("{}{path}", app.origin)
    );
}

#[tokio::test]
async fn publisher_capabilities_are_checked_at_both_steps() {
    let mut app = app();
    let public = json!({"kind":"html","visibility":"public"});
    let bytes = b"hello";
    assert!(matches!(
        start(&app, "unknown", bytes, public.clone()).await,
        Err(Status::UNAUTHORIZED)
    ));
    assert!(matches!(
        start(&app, "editor", bytes, public.clone()).await,
        Err(Status::FORBIDDEN)
    ));
    let id = upload(&app, "publisher", bytes, public).await;
    assert_eq!(
        read(&app, &format!("/v/{id}"), true, None).await.0,
        Status::NOT_FOUND
    );
    assert_eq!(
        finish(&app, "editor", &id).await.unwrap_err(),
        Status::FORBIDDEN
    );
    app.public = false;
    assert_eq!(
        finish(&app, "publisher", &id).await.unwrap_err(),
        Status::FORBIDDEN
    );
    app.public = true;
    let first = finish(&app, "publisher", &id).await.unwrap().0;
    assert_eq!(finish(&app, "publisher", &id).await.unwrap().0, first);
    assert_eq!(
        read(&app, &format!("/v/{id}"), false, None).await.0,
        Status::OK
    );
    app.public = false;
    assert_eq!(
        read(&app, &format!("/v/{id}"), false, None).await.0,
        Status::NOT_FOUND
    );
}

#[tokio::test]
async fn private_by_default_and_only_sandboxed_content_reaches_the_reader() {
    let app = app();
    let page = br#"<!doctype html><title>Hidden label</title><style>main{color:green}</style><main class="layout"><section>Example report</section></main>"#;
    let id = upload(&app, "editor", page, json!({"kind":"html"})).await;
    assert_eq!(
        finish(&app, "publisher", &id).await.unwrap_err(),
        Status::FORBIDDEN
    );
    let _ = finish(&app, "editor", &id).await.unwrap();
    let path = format!("/v/{id}");
    let (status, _, body) = read(&app, &path, false, None).await;
    assert_eq!(status, Status::FORBIDDEN);
    let denied = std::str::from_utf8(&body).unwrap();
    assert!(denied.contains("Access denied"));
    assert!(denied.contains("<title>Artifact Publisher</title>"));
    assert!(!denied.contains("Example report") && !denied.contains("Hidden label"));
    let (status, h, body) = read(&app, &path, true, None).await;
    assert_eq!(status, Status::OK);
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert!(
        h["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("script-src 'none'")
    );
    let html = std::str::from_utf8(&body).unwrap();
    for fragment in [
        "<strong>Artifact Publisher</strong>",
        "sandbox ",
        "srcdoc=",
        "&lt;main class=&quot;layout&quot;",
        "&lt;section&gt;Example report",
        "main{color:green}",
    ] {
        assert!(html.contains(fragment), "{fragment}");
    }
    assert!(!html.contains("Hidden label"));
    assert_eq!(
        read(&app, &format!("/media/{id}"), true, None).await.0,
        Status::NOT_FOUND
    );
}

#[tokio::test]
async fn a_mismatched_upload_or_non_video_cannot_go_live() {
    let app = app();
    let ticket = start(&app, "editor", b"abcd", json!({"kind":"mp4"}))
        .await
        .unwrap();
    let id = ticket.id;
    let token = &ticket.headers["x-upload-token"];
    assert!(
        app.store
            .accept_local(&id, token, Bytes::from_static(b"dcba"))
            .await
            .is_err()
    );
    app.store
        .accept_local(&id, token, Bytes::from_static(b"abcd"))
        .await
        .unwrap();
    assert!(
        app.store
            .accept_local(&id, token, Bytes::from_static(b"abcd"))
            .await
            .is_err()
    );
    assert_eq!(
        finish(&app, "editor", &id).await.unwrap_err(),
        Status::UNPROCESSABLE_ENTITY
    );
    assert!(
        app.store
            .head(&format!("live/{id}"))
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn video_ranges_require_reader_access_and_support_seeking() {
    let app = app();
    let bytes = b"\0\0\0\x10ftypisom\0\0\0\0";
    let id = upload(&app, "editor", bytes, json!({"kind":"mp4"})).await;
    let _ = finish(&app, "editor", &id).await.unwrap();
    let path = format!("/media/{id}");
    assert_eq!(
        read(&app, &path, false, Some("bytes=4-7")).await.0,
        Status::FORBIDDEN
    );
    let (status, h, body) = read(&app, &path, true, Some("bytes=4-7")).await;
    assert_eq!(status, Status::PARTIAL_CONTENT);
    assert_eq!(h["content-range"], "bytes 4-7/16");
    assert_eq!(&body[..], b"ftyp");
    let (_, other, end) = read(&app, &path, true, Some("bytes=-4")).await;
    assert_eq!(other["etag"], h["etag"]);
    assert_eq!(&end[..], &bytes[12..]);
    for bad in [
        "bytes=16-",
        "bytes=4-1",
        "bytes=-0",
        "bytes=0-1,4-5",
        "invalid",
    ] {
        let (status, h, _) = read(&app, &path, true, Some(bad)).await;
        assert_eq!(status, Status::RANGE_NOT_SATISFIABLE);
        assert_eq!(h["content-range"], "bytes */16");
    }
}

#[test]
fn deadlines_are_inclusive_and_lengths_are_bounded() {
    let now = 1_800_000_000;
    let mut input =
        json!({"kind":"html","size":1,"sha256":digest(b"a"),"expires_at":"2030-01-01T00:00:00Z"});
    let check = |v: &Value| {
        serde_json::from_value::<Request>(v.clone())
            .unwrap()
            .prepare("test".into(), now)
    };
    let (id, m) = check(&input).unwrap();
    assert_eq!(m.visibility, Visibility::Private);
    assert!(!expired(&id, 1_893_456_000 - 1));
    assert!(expired(&id, 1_893_456_000));
    assert!(id.starts_with("1893456000a"));
    assert_eq!(storage::upload_seconds(&id, 1_893_455_990).unwrap(), 10);
    assert!(storage::upload_seconds(&id, 1_893_456_000).is_err());
    input["size"] = (MIB / 2 + 1).into();
    assert!(check(&input).is_err());
    input["kind"] = "mp4".into();
    input["size"] = (100 * MIB + 1).into();
    assert!(check(&input).is_err());
    input["size"] = 1.into();
    input["expires_at"] = "2020-01-01T00:00:00Z".into();
    assert!(check(&input).is_err());
    input["expires_at"] = Value::Null;
    input["on_expire"] = "delete".into();
    assert!(check(&input).is_err());
}

#[tokio::test]
async fn retention_can_resume_after_copy_and_deleted_bytes_stay_deleted() {
    let app = app();
    for action in ["archive", "delete"] {
        let spec = json!({"kind":"html","expires_at":"2035-01-01T00:00:00Z","on_expire":action});
        let id = upload(&app, "editor", b"content", spec).await;
        let _ = finish(&app, "editor", &id).await.unwrap();
        let deadline = id[..10].parse::<i64>().unwrap();
        let live = format!("live/{id}");
        let archive = format!("archive/{id}");
        assert_eq!(sweep(app.store.as_ref(), deadline - 1).await.unwrap(), 0);
        if action == "archive" {
            // Simulate interruption after a successful copy, before deletion.
            app.store
                .copy(&live, &archive, &digest(b"content"))
                .await
                .unwrap();
        }
        assert_eq!(sweep(app.store.as_ref(), deadline).await.unwrap(), 1);
        assert_eq!(sweep(app.store.as_ref(), deadline).await.unwrap(), 0);
        assert!(app.store.head(&live).await.unwrap().is_none());
        assert!(
            app.store
                .head(&format!("stage/{id}"))
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            app.store.head(&archive).await.unwrap().is_some(),
            action == "archive"
        );
        assert_eq!(
            read(&app, &format!("/v/{id}"), true, None).await.0,
            Status::NOT_FOUND
        );
    }
}

#[cfg(feature = "cloud")]
#[tokio::test]
async fn http_api_v2_preserves_cookies_and_binary_video() {
    use lambda_http::IntoResponse;
    let app = app();
    let bytes = b"\0\0\0\x10ftypisom\0\0\0\0\xff\x80";
    let id = upload(&app, "editor", bytes, json!({"kind":"mp4"})).await;
    let _ = finish(&app, "editor", &id).await.unwrap();
    let path = format!("/media/{id}");
    let event = json!({
        "version":"2.0","routeKey":"$default","rawPath":path,"rawQueryString":"",
        "headers":{"host":"viewer.example.org","range":"bytes=16-17"},
        "cookies":["unrelated=test","relaypage-dev=reader"],
        "requestContext":{"stage":"$default","domainName":"viewer.example.org",
            "http":{"method":"GET","path":path,"protocol":"HTTP/1.1","sourceIp":"127.0.0.1","userAgent":"test"}},
        "isBase64Encoded":false
    });
    let request = lambda_http::request::from_str(&event.to_string()).unwrap();
    let response = router(app, false)
        .oneshot(request)
        .await
        .unwrap()
        .into_response()
        .await;
    assert_eq!(response.status(), Status::PARTIAL_CONTENT);
    assert_eq!(response.body(), &lambda_http::Body::Binary(vec![255, 128]));
}
