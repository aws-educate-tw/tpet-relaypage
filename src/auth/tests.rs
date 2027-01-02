use super::*;
use axum::http::header::LOCATION;
use jsonwebtoken::{EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::json;

const ID: &str = "4000000000a0123456789abcdef0123456789abcdef";
const ISSUER: &str = "https://issuer.example.org/pool";

fn provider() -> Cognito {
    Cognito::new(
        "https://viewer.example.org",
        ISSUER,
        "https://login.example.org",
        "exampleclient".into(),
        Some("readers".into()),
    )
    .unwrap()
}

fn with_cookie(value: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(COOKIE, value.parse().unwrap());
    headers
}

#[tokio::test]
async fn no_provider_or_bad_identifiers_fail_closed() {
    let auth = Auth::default();
    assert_eq!(
        auth.authorize(&HeaderMap::new(), ID)
            .await
            .unwrap_err()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        auth.callback(&HeaderMap::new(), "").await.status(),
        StatusCode::FORBIDDEN
    );
    let auth = Auth(Some(Arc::new(provider())));
    assert_eq!(
        auth.authorize(&HeaderMap::new(), "//example.org")
            .await
            .unwrap_err()
            .status(),
        StatusCode::FORBIDDEN
    );
    for bad in [
        "http://example.org",
        "https://x@example.org",
        "https://example.org/extra",
        "https://example.org#x",
    ] {
        assert!(
            Cognito::new(
                "https://viewer.example.org",
                ISSUER,
                bad,
                "app".into(),
                None
            )
            .is_err()
        );
    }
}

#[tokio::test]
async fn login_binds_callback_and_pkce_to_the_browser() {
    let auth = Auth(Some(Arc::new(provider())));
    let response = auth.authorize(&HeaderMap::new(), ID).await.unwrap_err();
    let raw = response.headers()[SET_COOKIE].to_str().unwrap();
    assert!(raw.ends_with("; Path=/; Max-Age=300; Secure; HttpOnly; SameSite=Lax"));
    let headers = with_cookie(raw.split(';').next().unwrap());
    let flow = cookie(&headers, FLOW).unwrap();
    let mut parts = flow.split('.');
    let state = parts.next().unwrap();
    let verifier = parts.next().unwrap();
    let nonce = parts.next().unwrap();
    assert_eq!(parts.next(), Some(ID));

    let location = response.headers()[LOCATION].to_str().unwrap();
    assert!(!location.contains(ID));
    assert!(!location.contains(verifier));
    let url = Url::parse(location).unwrap();
    assert_eq!(url.host_str(), Some("login.example.org"));
    assert_eq!(url.path(), "/oauth2/authorize");
    let params = url
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    assert_eq!(
        params["redirect_uri"],
        "https://viewer.example.org/callback"
    );
    assert_eq!(params["state"], state);
    assert_eq!(params["nonce"], nonce);
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(
        params["code_challenge"],
        B64.encode(Sha256::digest(verifier))
    );
    let provider = auth.0.as_ref().unwrap();
    let expired = format!("{state}.{verifier}.{nonce}.{ID}.0");
    for (input, query, expected) in [
        ("invalid", "", Denial::InvalidFlow),
        (expired.as_str(), "", Denial::ExpiredFlow),
        (flow, "error=synthetic", Denial::ProviderDeclined),
        (flow, "state=wrong", Denial::StateMismatch),
        (flow, "code=x&code=y", Denial::DuplicateParameter),
        (flow, &format!("state={state}"), Denial::MissingCode),
    ] {
        assert_eq!(provider.complete(input, query).await.unwrap_err(), expected);
    }
    for query in [
        "state=incorrect&code=synthetic".to_string(),
        format!("state={state}&code=x&code=y"),
        format!("state={state}&state={state}&code=x"),
        format!("state={state}&error=access_denied"),
    ] {
        let denied = auth.callback(&headers, &query).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(denied.headers().get_all(SET_COOKIE).iter().count(), 1);
        assert!(!denied.headers().contains_key(LOCATION));
        assert!(
            denied.headers()[SET_COOKIE]
                .to_str()
                .unwrap()
                .contains("Max-Age=0")
        );
        assert!(
            axum::body::to_bytes(denied.into_body(), 0)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

fn signing_fixture() -> (Cognito, Header, EncodingKey) {
    // Test keys exist only in this process.
    let private = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
    let signer = EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes());
    let set = serde_json::from_value(json!({"keys": [{
        "alg":"RS256", "kid":"test", "use":"sig", "kty":"RSA",
        "n":B64.encode(private.n().to_bytes_be()), "e":B64.encode(private.e().to_bytes_be())
    }]}))
    .unwrap();
    let mut provider = provider();
    *provider.keys.get_mut() = KeyCache {
        loaded: Some((Instant::now(), set)),
        last_attempt: Some(Instant::now()),
    };
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test".to_owned());
    (provider, header, signer)
}

#[tokio::test]
async fn callback_exchanges_the_code_and_opens_the_original_view() {
    check_callback(ID).await;
    check_callback("9999999999m0123456789abcdef0123456789abcdef").await;
}

async fn check_callback(id: &str) {
    use axum::{Form, Json, Router, routing::post};
    use std::collections::HashMap;

    let (mut provider, header, signer) = signing_fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    // Only this test instance uses a plaintext loopback token endpoint.
    provider.domain = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    provider.http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let auth = Auth(Some(Arc::new(provider)));
    let login = auth.authorize(&HeaderMap::new(), id).await.unwrap_err();
    let flow = login.headers()[SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let location = Url::parse(login.headers()[LOCATION].to_str().unwrap()).unwrap();
    let params = location.query_pairs().collect::<HashMap<_, _>>();
    let challenge = params["code_challenge"].to_string();
    let claims = json!({
        "iss":ISSUER, "aud":"exampleclient", "sub":"example-user", "exp":get_current_timestamp()+300,
        "token_use":"id", "nonce":params["nonce"], "cognito:groups":["readers"]
    });
    let token = encode(&header, &claims, &signer).unwrap();
    let app = Router::new().route(
        "/oauth2/token",
        post(
            move |Form(grant): Form<HashMap<String, String>>| async move {
                assert_eq!(grant.len(), 5);
                assert_eq!(grant["grant_type"], "authorization_code");
                assert_eq!(grant["client_id"], "exampleclient");
                assert_eq!(grant["redirect_uri"], "https://viewer.example.org/callback");
                match grant["code"].as_str() {
                    "rejected" => return StatusCode::BAD_REQUEST.into_response(),
                    "malformed" => return Json(json!({"other": "synthetic"})).into_response(),
                    _ => assert_eq!(grant["code"], "synthetic+code"),
                }
                assert_eq!(
                    B64.encode(Sha256::digest(&grant["code_verifier"])),
                    challenge
                );
                Json(json!({"id_token":token})).into_response()
            },
        ),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for (code, reason) in [
        ("rejected", Denial::ExchangeStatus),
        ("malformed", Denial::ExchangeResponse),
    ] {
        let query = format!("code={code}&state={}", params["state"]);
        let provider = auth.0.as_ref().unwrap();
        let value = cookie(&with_cookie(flow), FLOW).unwrap().to_owned();
        assert_eq!(provider.complete(&value, &query).await.unwrap_err(), reason);
    }
    let query = format!("code=synthetic%2Bcode&state={}", params["state"]);
    let response = auth.callback(&with_cookie(flow), &query).await;
    server.abort();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[LOCATION], format!("/v/{id}"));
    let mut cookies = response
        .headers()
        .get_all(SET_COOKIE)
        .iter()
        .map(|h| h.to_str().unwrap());
    let session = cookies.next().unwrap();
    assert!(session.starts_with(SESSION) && session.ends_with("Secure; HttpOnly; SameSite=Lax"));
    let cleared = cookies.next().unwrap();
    assert!(cleared.starts_with(FLOW) && cleared.contains("Max-Age=0"));
    let reader = with_cookie(session.split(';').next().unwrap());
    assert!(auth.authorize(&reader, id).await.is_ok());
}

#[tokio::test]
async fn signed_session_requires_the_right_pool_client_group_and_nonce() {
    let (provider, mut header, signer) = signing_fixture();
    let provider = Arc::new(provider);
    let now = get_current_timestamp();
    let claims = json!({
        "iss":ISSUER, "aud":"exampleclient", "sub":"example-user", "exp":now+300,
        "token_use":"id", "nonce":"test-nonce", "cognito:groups":["readers"]
    });
    let token = encode(&header, &claims, &signer).unwrap();
    let success = provider.session(&token, "test-nonce", ID).await.unwrap();
    assert_eq!(success.headers()[LOCATION], format!("/v/{ID}"));
    let auth = Auth(Some(provider.clone()));
    let hdr = with_cookie(
        success.headers()[SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap(),
    );
    assert!(auth.authorize(&hdr, ID).await.is_ok());
    assert_eq!(
        provider.session(&token, "different", ID).await.unwrap_err(),
        Denial::NonceMismatch
    );
    for (field, invalid, reason) in [
        (
            "iss",
            json!("https://issuer.example.org/other"),
            Denial::InvalidIssuer,
        ),
        ("aud", json!("otherclient"), Denial::InvalidAudience),
        ("exp", json!(now), Denial::TokenTime),
        ("token_use", json!("access"), Denial::InvalidToken),
        ("cognito:groups", json!(["other"]), Denial::MissingGroup),
        ("cognito:groups", json!([]), Denial::MissingGroup),
        ("sub", json!(""), Denial::InvalidToken),
        ("nonce", json!(null), Denial::ClaimFormat),
    ] {
        let mut changed = claims.clone();
        changed[field] = invalid;
        let invalid = encode(&header, &changed, &signer).unwrap();
        assert_eq!(
            provider.verify(&invalid).await.err(),
            Some(reason),
            "{field}"
        );
    }
    header.kid = Some("unknown".to_owned());
    let unknown = encode(&header, &claims, &signer).unwrap();
    assert_eq!(
        provider.verify(&unknown).await.err(),
        Some(Denial::KeyUnavailable)
    );
    assert_eq!(
        provider.verify(&"x".repeat(3801)).await.err(),
        Some(Denial::OversizedToken)
    );
    let invalid = with_cookie(&format!("{SESSION}={token}x"));
    assert_eq!(
        auth.authorize(&invalid, ID).await.unwrap_err().status(),
        StatusCode::FORBIDDEN
    );
}
