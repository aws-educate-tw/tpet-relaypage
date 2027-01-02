use crate::{App, catalog, model::*};
use axum::{
    body::{Body, Bytes},
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::{DateTime, Utc};
use std::{borrow::Cow, collections::HashSet};

// Browser failures should be readable without showing any publication metadata.
// Preserve status and cookie-clearing headers from the authorization step.
pub async fn explain_status(mut response: Response) -> Response {
    let (title, detail) = match response.status() {
        Status::FORBIDDEN => (
            "Access denied",
            "Open the original link with an authorized account.",
        ),
        Status::NOT_FOUND => (
            "Link unavailable",
            "Check the address or ask the publisher for a new link.",
        ),
        Status::GONE => ("This link has expired", "Ask the publisher for a new link."),
        Status::SERVICE_UNAVAILABLE => ("Temporarily unavailable", "Please try again later."),
        _ => return response,
    };
    let html = include_str!("viewer.html")
        .replace("VISIBILITY", response.status().as_str())
        .replace("DEADLINE", "")
        .replace(
            "CONTENT",
            &format!("<section><h1>{title}</h1><p>{detail}</p></section>"),
        );
    response.headers_mut().remove(header::CONTENT_LENGTH);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        "text/html; charset=utf-8".parse().unwrap(),
    );
    *response.body_mut() = Body::from(html);
    response
}

fn isolate(raw: &str) -> String {
    // Drop navigations, executable markup and remote subresources. Rendering
    // still takes place in an opaque origin with no sandbox permissions.
    let clean = ammonia::Builder::default()
        .rm_clean_content_tags(&["style"])
        .add_tags(&["style", "main", "section"])
        .add_clean_content_tags(&["title"])
        .add_generic_attributes(&["class", "style", "id"])
        .link_rel(None)
        .url_relative(ammonia::UrlRelative::Deny)
        .url_schemes(HashSet::from(["data"]))
        .attribute_filter(|element, attr, value| {
            if matches!(attr, "href" | "cite") {
                return None;
            }
            if attr == "src"
                && (element != "img"
                    || !["png", "jpeg", "webp", "gif"]
                        .iter()
                        .any(|kind| value.starts_with(&format!("data:image/{kind};base64,"))))
            {
                return None;
            }
            Some(Cow::Borrowed(value))
        })
        .clean(raw)
        .to_string();
    let escaped = clean
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<iframe title="Shared page" sandbox referrerpolicy="no-referrer" srcdoc="&lt;!doctype html&gt;&lt;meta charset=utf-8&gt;&lt;meta http-equiv=Content-Security-Policy content=&quot;default-src 'none'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'&quot;&gt;{escaped}"></iframe>"#
    )
}

async fn access(
    app: &App,
    id: &str,
    headers: &HeaderMap,
    redirect: bool,
) -> Result<(crate::storage::Object, i64), Response> {
    if !catalog::viewer_id(id) {
        return Err(Status::NOT_FOUND.into_response());
    }
    let (expected, deadline) = if catalog::managed_id(id) {
        let row = app
            .catalog
            .as_ref()
            .ok_or_else(|| Status::SERVICE_UNAVAILABLE.into_response())?
            .get(id)
            .await
            .map_err(|_| Status::SERVICE_UNAVAILABLE.into_response())?
            .ok_or_else(|| Status::NOT_FOUND.into_response())?;
        if row.id != id || row.status == catalog::Status::Pending {
            return Err(Status::NOT_FOUND.into_response());
        }
        if !row.visible(Utc::now().timestamp()) {
            return Err(Status::GONE.into_response());
        }
        if row.expires_at.is_some_and(|t| t >= NEVER) {
            return Err(Status::SERVICE_UNAVAILABLE.into_response());
        }
        (Some(row.manifest), row.expires_at.unwrap_or(NEVER))
    } else {
        (None, id[..10].parse::<i64>().unwrap())
    };
    if deadline <= Utc::now().timestamp() {
        return Err(Status::GONE.into_response());
    }
    if redirect {
        return Err(Redirect::to(&format!("{}/v/{id}", app.origin)).into_response());
    }
    let object = app
        .store
        .head(&format!("live/{id}"))
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE.into_response())?
        .ok_or_else(|| Status::NOT_FOUND.into_response())?;
    if expected.is_some_and(|m| m != object.manifest) {
        return Err(Status::SERVICE_UNAVAILABLE.into_response());
    }
    match object.manifest.visibility {
        Visibility::Public if !app.public => return Err(Status::NOT_FOUND.into_response()),
        Visibility::Private => {
            let local = app.dev_reader.as_ref().is_some_and(|expected| {
                headers
                    .get(header::COOKIE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|cookies| {
                        cookies
                            .split(';')
                            .find_map(|c| c.trim().strip_prefix("relaypage-dev="))
                    })
                    .is_some_and(|token| digest(token.as_bytes()) == *expected)
            });
            if !local {
                app.auth.authorize(headers, id).await?;
            }
        }
        Visibility::Public => {}
    }
    if deadline <= Utc::now().timestamp() {
        return Err(Status::GONE.into_response());
    }
    Ok((object, deadline))
}

pub async fn page(
    State(app): State<App>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Response> {
    // Start login on the callback host so its host-only flow cookie survives.
    // Staging and rollback use the API host. This marker never grants access.
    let via_edge = headers.get("x-relaypage-edge").is_some_and(|v| v == "1");
    let redirect = method == Method::GET
        && app
            .viewer_via_edge
            .is_some_and(|expected| expected != via_edge);
    let (object, deadline) = access(&app, &id, &headers, redirect).await?;
    let meta = object.manifest;
    let body = match meta.kind {
        Kind::Html => {
            let raw = app
                .store
                .read(&format!("live/{id}"), &object.etag, 0, meta.size - 1)
                .await
                .map_err(|_| Status::SERVICE_UNAVAILABLE.into_response())?;
            isolate(
                std::str::from_utf8(&raw)
                    .map_err(|_| Status::UNPROCESSABLE_ENTITY.into_response())?,
            )
        }
        Kind::Mp4 => format!(
            r#"<main><video controls playsinline preload="metadata" src="/media/{id}"></video></main>"#
        ),
    };
    let visibility = match meta.visibility {
        Visibility::Public => "Public",
        Visibility::Private => "Private",
    };
    let deadline = match deadline {
        NEVER => String::new(),
        t => format!(
            "Expires {}",
            DateTime::from_timestamp(t, 0)
                .unwrap()
                .format("%Y-%m-%d %H:%M:%S UTC")
        ),
    };
    let html = include_str!("viewer.html")
        .replace("VISIBILITY", visibility)
        .replace("DEADLINE", &deadline)
        .replace("CONTENT", &body);
    if html.len() > 4 * MIB as usize {
        return Err(Status::PAYLOAD_TOO_LARGE.into_response());
    }
    Ok(Html(html).into_response())
}

// Stay below the synchronous Lambda limit, including base64 expansion.
const CHUNK: u64 = 3 * MIB;
fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    fn number(s: &str) -> Option<u64> {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    }
    let (lo, hi) = value.strip_prefix("bytes=")?.split_once('-')?;
    if lo.is_empty() {
        let n = number(hi)?;
        return (n > 0).then_some((size.saturating_sub(n.min(CHUNK)), size - 1));
    }
    let start = number(lo)?;
    if start >= size {
        return None;
    }
    let end = if hi.is_empty() {
        size - 1
    } else {
        number(hi)?.min(size - 1)
    };
    (end >= start).then_some((start, end.min(start + CHUNK - 1)))
}

pub async fn media(
    State(app): State<App>,
    Path(id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let (object, _) = access(&app, &id, &headers, false).await.map_err(|r| {
        if r.status().is_redirection() {
            Status::FORBIDDEN.into_response()
        } else {
            r
        }
    })?;
    if object.manifest.kind != Kind::Mp4 {
        return Err(Status::NOT_FOUND.into_response());
    }
    let size = object.manifest.size;
    let head = method == Method::HEAD;
    let requested = headers.get(header::RANGE);
    let selection = if head {
        Some((0, size - 1))
    } else if let Some(v) = requested {
        v.to_str().ok().and_then(|s| range(s, size))
    } else {
        Some((0, size.min(CHUNK) - 1))
    };
    let Some((start, end)) = selection else {
        return Err((
            Status::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{size}"))],
        )
            .into_response());
    };
    let data = if head {
        Bytes::new()
    } else {
        app.store
            .read(&format!("live/{id}"), &object.etag, start, end)
            .await
            .map_err(|_| Status::SERVICE_UNAVAILABLE.into_response())?
    };
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::ETAG, format!(r#""{id}""#))
        .header(header::CONTENT_LENGTH, end - start + 1);
    if !head && (requested.is_some() || size > CHUNK) {
        response = response
            .status(Status::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
    }
    Ok(response.body(Body::from(data)).unwrap())
}
