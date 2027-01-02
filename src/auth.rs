//! Browser sessions for private views. Publishing credentials are never accepted here.
use std::{
    env,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use axum::{
    http::{
        HeaderMap, StatusCode,
        header::{COOKIE, SET_COOKIE},
    },
    response::{IntoResponse, Redirect, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header, get_current_timestamp,
    jwk::{JwkSet, KeyAlgorithm, PublicKeyUse},
};
use rand::{RngCore, rngs::OsRng};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use url::{Url, form_urlencoded};

const FLOW: &str = "__Host-relaypage-flow";
const SESSION: &str = "__Host-relaypage-id";
const LOGIN_TTL: u64 = 300;

// Only fieldless variants may reach the log. Provider errors can contain secrets.
#[derive(Debug, PartialEq, Eq)]
enum Denial {
    MissingFlow,
    InvalidFlow,
    ExpiredFlow,
    DuplicateParameter,
    ProviderDeclined,
    StateMismatch,
    MissingCode,
    ExchangeTransport,
    ExchangeStatus,
    ExchangeResponse,
    OversizedToken,
    InvalidHeader,
    KeyUnavailable,
    InvalidIssuer,
    InvalidAudience,
    TokenTime,
    ClaimFormat,
    InvalidToken,
    MissingGroup,
    NonceMismatch,
}

#[derive(Clone, Default)]
pub struct Auth(Option<Arc<Cognito>>);

struct Cognito {
    issuer: String,
    domain: Url,
    client_id: String,
    callback: String,
    group: Option<String>,
    http: reqwest::Client,
    keys: Mutex<KeyCache>,
}

#[derive(Default)]
struct KeyCache {
    last_attempt: Option<Instant>,
    loaded: Option<(Instant, JwkSet)>,
}

#[derive(Deserialize)]
struct Claims {
    sub: String,
    token_use: String,
    exp: u64,
    nonce: String,
    #[serde(default, rename = "cognito:groups")]
    groups: Vec<String>,
}

impl Auth {
    pub fn from_env(base_url: &str) -> Result<Self> {
        let issuer = env::var("RELAYPAGE_ISSUER").unwrap_or_default();
        if issuer.is_empty() {
            return Ok(Self::default());
        }
        let domain = env::var("RELAYPAGE_COGNITO_DOMAIN")?;
        let client_id = env::var("RELAYPAGE_CLIENT_ID")?;
        let group = match env::var("RELAYPAGE_GROUP") {
            Ok(v) if !v.is_empty() => Some(v),
            Ok(_) | Err(env::VarError::NotPresent) => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self(Some(Arc::new(Cognito::new(
            base_url, &issuer, &domain, client_id, group,
        )?))))
    }

    pub async fn authorize(&self, headers: &HeaderMap, id: &str) -> Result<(), Response> {
        let Some(provider) = &self.0 else {
            return Err(StatusCode::FORBIDDEN.into_response());
        };
        if !crate::catalog::viewer_id(id) {
            return Err(StatusCode::FORBIDDEN.into_response());
        }
        if let Some(token) = cookie(headers, SESSION) {
            if provider.verify(token).await.is_ok() {
                return Ok(());
            }
            let mut denied = StatusCode::FORBIDDEN.into_response();
            set_cookie(&mut denied, SESSION, "", 0);
            return Err(denied);
        }
        Err(provider.login(id))
    }

    pub async fn callback(&self, headers: &HeaderMap, query: &str) -> Response {
        let result = match (&self.0, cookie(headers, FLOW)) {
            (Some(provider), Some(flow)) => provider.complete(flow, query).await,
            _ => Err(Denial::MissingFlow),
        };
        let mut response = result.unwrap_or_else(|reason| {
            eprintln!("viewer_callback_denied {reason:?}");
            StatusCode::FORBIDDEN.into_response()
        });
        set_cookie(&mut response, FLOW, "", 0);
        response
    }
}

fn https(value: &str) -> Result<Url> {
    let url = Url::parse(value)?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected an HTTPS URL without credentials, query or fragment"
    );
    Ok(url)
}

impl Cognito {
    fn new(
        base: &str,
        issuer: &str,
        domain: &str,
        client_id: String,
        group: Option<String>,
    ) -> Result<Self> {
        let domain = https(domain)?;
        ensure!(
            domain.path() == "/" && https(base)?.path() == "/",
            "expected HTTPS origins"
        );
        ensure!(
            https(issuer)?.path() != "/" && !client_id.trim().is_empty(),
            "missing user pool or app client"
        );
        Ok(Self {
            issuer: issuer.trim_end_matches('/').to_owned(),
            domain,
            client_id,
            callback: format!("{}/callback", base.trim_end_matches('/')),
            group,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()?,
            keys: Mutex::default(),
        })
    }

    fn login(&self, id: &str) -> Response {
        let verifier = random_value();
        let nonce = random_value();
        let state = random_value();
        let mut url = self.domain.clone();
        url.set_path("/oauth2/authorize");
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.callback)
            .append_pair("response_type", "code")
            .append_pair("scope", "openid")
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &B64.encode(Sha256::digest(&verifier)))
            .append_pair("nonce", &nonce)
            .append_pair("state", &state);

        let mut response = Redirect::to(url.as_str()).into_response();
        let until = get_current_timestamp() + LOGIN_TTL;
        let flow = format!("{state}.{verifier}.{nonce}.{id}.{until}");
        set_cookie(&mut response, FLOW, &flow, LOGIN_TTL);
        response
    }

    async fn complete(&self, flow: &str, query: &str) -> Result<Response, Denial> {
        #[derive(Deserialize)]
        struct Tokens {
            id_token: String,
        }

        let [state, verifier, nonce, id, until]: [&str; 5] = flow
            .split('.')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| Denial::InvalidFlow)?;
        if !crate::catalog::viewer_id(id) || [state, verifier, nonce].iter().any(|v| v.len() != 43)
        {
            return Err(Denial::InvalidFlow);
        }
        if until.parse::<u64>().map_err(|_| Denial::InvalidFlow)? <= get_current_timestamp() {
            return Err(Denial::ExpiredFlow);
        }
        let mut code = None;
        let mut returned_state = None;
        for (name, value) in form_urlencoded::parse(query.as_bytes()) {
            match name.as_ref() {
                "code" if code.is_none() => code = Some(value),
                "state" if returned_state.is_none() => returned_state = Some(value),
                "code" | "state" => return Err(Denial::DuplicateParameter),
                "error" => return Err(Denial::ProviderDeclined),
                _ => {}
            }
        }
        if returned_state.as_deref() != Some(state) {
            return Err(Denial::StateMismatch);
        }
        let code = code.filter(|v| !v.is_empty()).ok_or(Denial::MissingCode)?;
        let tokens = self
            .http
            .post(
                self.domain
                    .join("/oauth2/token")
                    .map_err(|_| Denial::ExchangeTransport)?,
            )
            .form(&[
                ("grant_type", "authorization_code"),
                ("client_id", &self.client_id),
                ("code", &code),
                ("redirect_uri", &self.callback),
                ("code_verifier", verifier),
            ])
            .send()
            .await
            .map_err(|_| Denial::ExchangeTransport)?
            .error_for_status()
            .map_err(|_| Denial::ExchangeStatus)?
            .json::<Tokens>()
            .await
            .map_err(|_| Denial::ExchangeResponse)?;

        self.session(&tokens.id_token, nonce, id).await
    }

    async fn session(&self, token: &str, nonce: &str, id: &str) -> Result<Response, Denial> {
        let claims = self.verify(token).await?;
        if claims.nonce != nonce {
            return Err(Denial::NonceMismatch);
        }
        let mut response = Redirect::to(&format!("/v/{id}")).into_response();
        let remaining = claims.exp.saturating_sub(get_current_timestamp());
        set_cookie(&mut response, SESSION, token, remaining);
        Ok(response)
    }

    async fn verify(&self, jwt: &str) -> Result<Claims, Denial> {
        use jsonwebtoken::errors::ErrorKind;
        if jwt.len() > 3800 {
            return Err(Denial::OversizedToken);
        }
        let header = decode_header(jwt).map_err(|_| Denial::InvalidHeader)?;
        if header.alg != Algorithm::RS256 {
            return Err(Denial::InvalidHeader);
        }
        let key = self
            .key(&header.kid.ok_or(Denial::InvalidHeader)?)
            .await
            .map_err(|_| Denial::KeyUnavailable)?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.set_issuer(&[&self.issuer]);
        validation.set_audience(&[&self.client_id]);
        validation.leeway = 0;
        validation.validate_nbf = true;
        let claims = decode::<Claims>(jwt, &key, &validation)
            .map_err(|error| match error.kind() {
                ErrorKind::InvalidIssuer => Denial::InvalidIssuer,
                ErrorKind::InvalidAudience => Denial::InvalidAudience,
                ErrorKind::ExpiredSignature | ErrorKind::ImmatureSignature => Denial::TokenTime,
                ErrorKind::Json(_) | ErrorKind::MissingRequiredClaim(_) => Denial::ClaimFormat,
                _ => Denial::InvalidToken,
            })?
            .claims;
        if claims.token_use != "id" || claims.sub.is_empty() || claims.nonce.is_empty() {
            return Err(Denial::InvalidToken);
        }
        if claims.exp <= get_current_timestamp() {
            return Err(Denial::TokenTime);
        }
        if self
            .group
            .as_ref()
            .is_some_and(|group| !claims.groups.contains(group))
        {
            return Err(Denial::MissingGroup);
        }
        Ok(claims)
    }

    async fn key(&self, kid: &str) -> Result<DecodingKey> {
        // Serialize refreshes and bound requests caused by unknown key IDs, including failures.
        let mut cache = self.keys.lock().await;
        let fresh = cache
            .loaded
            .as_ref()
            .is_some_and(|(at, set)| at.elapsed().as_secs() < 900 && set.find(kid).is_some());
        if !fresh {
            ensure!(
                cache
                    .last_attempt
                    .is_none_or(|at| at.elapsed().as_secs() >= 30),
                "keys unavailable"
            );
            cache.last_attempt = Some(Instant::now());
            let keys = self
                .http
                .get(format!("{}/.well-known/jwks.json", self.issuer))
                .send()
                .await?
                .error_for_status()?
                .json::<JwkSet>()
                .await?;
            cache.loaded = Some((Instant::now(), keys));
        }
        let jwk = cache
            .loaded
            .as_ref()
            .and_then(|(_, set)| set.find(kid))
            .context("unknown key")?;
        ensure!(
            jwk.common.key_algorithm == Some(KeyAlgorithm::RS256)
                && jwk.common.public_key_use == Some(PublicKeyUse::Signature),
            "invalid key type"
        );
        Ok(DecodingKey::from_jwk(jwk)?)
    }
}

fn random_value() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    B64.encode(bytes)
}

fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter_map(|(key, value)| (key == name).then_some(value));
    let first = values.next()?;
    values.next().is_none().then_some(first)
}

fn set_cookie(response: &mut Response, name: &str, value: &str, ttl: u64) {
    let cookie = format!("{name}={value}; Path=/; Max-Age={ttl}; Secure; HttpOnly; SameSite=Lax");
    response
        .headers_mut()
        .append(SET_COOKIE, cookie.parse().expect("validated cookie"));
}

#[cfg(test)]
mod tests;
