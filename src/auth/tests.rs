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
    for query in [
        "state=incorrect&code=synthetic".to_string(),
        format!("state={state}&code=x&code=y"),
        format!("state={state}&state={state}&code=x"),
        format!("state={state}&error=access_denied"),
    ] {
        let denied = auth.callback(&headers, &query).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(!denied.headers().contains_key(LOCATION));
        assert!(
            denied.headers()[SET_COOKIE]
                .to_str()
                .unwrap()
                .contains("Max-Age=0")
        );
    }
}

#[tokio::test]
async fn signed_session_requires_the_right_pool_client_group_and_nonce() {
    // Test keys exist only in this process.
    let private = RsaPrivateKey::new(&mut OsRng, 2048).unwrap();
    let signer = EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes());
    let set = serde_json::from_value(json!({"keys": [{
        "alg":"RS256", "kid":"test", "use":"sig", "kty":"RSA",
        "n":B64.encode(private.n().to_bytes_be()), "e":B64.encode(private.e().to_bytes_be())
    }]}))
    .unwrap();
    let provider = Arc::new(provider());
    *provider.keys.lock().await = KeyCache {
        loaded: Some((Instant::now(), set)),
        last_attempt: Some(Instant::now()),
    };
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test".to_owned());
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
    assert!(provider.session(&token, "different", ID).await.is_err());
    for (field, invalid) in [
        ("iss", json!("https://issuer.example.org/other")),
        ("aud", json!("otherclient")),
        ("exp", json!(now)),
        ("token_use", json!("access")),
        ("cognito:groups", json!(["other"])),
        ("cognito:groups", json!([])),
        ("sub", json!("")),
    ] {
        let mut changed = claims.clone();
        changed[field] = invalid;
        let invalid = encode(&header, &changed, &signer).unwrap();
        assert!(provider.verify(&invalid).await.is_err(), "{field}");
    }
    header.kid = Some("unknown".to_owned());
    let unknown = encode(&header, &claims, &signer).unwrap();
    assert!(provider.verify(&unknown).await.is_err());
    let invalid = with_cookie(&format!("{SESSION}={token}x"));
    assert_eq!(
        auth.authorize(&invalid, ID).await.unwrap_err().status(),
        StatusCode::FORBIDDEN
    );
}
