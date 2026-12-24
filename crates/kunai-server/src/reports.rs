//! Reports of share links (D249): a form at `/report` and `POST
//! /api/v1/reports`. Whoever reports a link hands it over, token and all, so
//! that the operator can open what it shows. The queue is therefore the one
//! place where the server keeps a token, and only until the report is closed:
//! then the row is overwritten. The queue is left out of backups. A report
//! says nothing about who made it.

use crate::api::{client_ip, now};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::{grants, pages};
use axum::extract::rejection::{FormRejection, JsonRejection};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Form, Json};
use kunai_core::grant::Token;
use kunai_core::links::{self, Target};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;

/// Longest reason, in bytes.
pub const MAX_REASON: usize = 2000;
/// Open reports kept at once, and of one link: more say nothing new.
const MAX_OPEN: u64 = 10_000;
const MAX_OF_LINK: u64 = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    link: String,
    reason: String,
}

type Addr = Option<Extension<ConnectInfo<SocketAddr>>>;

fn take(s: &AppState, headers: &HeaderMap, addr: Addr, r: &Report) -> ApiResult<()> {
    let ip = client_ip(s, headers, addr.map(|a| (a.0).0));
    s.limits.reports.take(&ip).map_err(|w| ApiError::too_many("rate_limited", "too many reports from this address; try again later", w))?;
    // The same gate as for opening it: a report must not tell faster than
    // the link itself which tokens exist.
    grants::gate(s, &ip)?;
    let reason = r.reason.trim();
    if reason.is_empty() || reason.len() > MAX_REASON {
        return Err(ApiError::bad(format!("say what is wrong with it, in 1 to {MAX_REASON} bytes")));
    }
    let base = s.cfg.public_url.trim_end_matches('/');
    let token = token_of(r.link.trim(), base)
        .ok_or_else(|| ApiError::bad(format!("that is not a share link of this instance: they look like {base}/s/ and 43 letters and digits")))?;
    let lookup = token.lookup();
    let c = s.db.conn();
    let pin: Option<String> = c.prepare_cached("SELECT pin FROM grants WHERE lookup = ?1")?.query_row([&lookup[..]], |r| r.get(0)).optional()?;
    let Some(pin) = pin else {
        drop(c);
        grants::missed(s, &ip);
        return Err(ApiError::new(StatusCode::NOT_FOUND, "link", "this link does not work any more, so there is nothing to remove"));
    };
    let open: u64 = c.query_row("SELECT count(*) FROM reports", [], |r| r.get(0))?;
    let same: u64 = c.query_row("SELECT count(*) FROM reports WHERE lookup = ?1", [&lookup[..]], |r| r.get(0))?;
    if same >= MAX_OF_LINK {
        return Ok(()); // it is known
    }
    if open >= MAX_OPEN {
        return Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "reports_full", "the queue of reports is full; write to the operator instead"));
    }
    c.execute(
        "INSERT INTO reports (link, lookup, pin, reason, created) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![format!("{base}/s/{}", token.text()), &lookup[..], pin, reason, now()],
    )?;
    tracing::info!("a share link was reported: kunai-server report list");
    Ok(())
}

/// The token of a share link of this instance, whatever path follows it.
fn token_of(link: &str, base: &str) -> Option<Token> {
    let rest = link.strip_prefix(base)?;
    let token = rest.strip_prefix("/s/")?.split(['/', '?', '#']).next()?;
    match links::parse(&format!("{base}/s/{token}")).ok()?.target {
        Target::Share(t, _) => Some(t),
        _ => None,
    }
}

const THANKS: &str = "The operator will look at it.";

/// `POST /api/v1/reports`, with `{"link", "reason"}`.
pub async fn submit(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Result<Json<Report>, JsonRejection>) -> ApiResult<Response> {
    let Json(r) = body.map_err(|_| ApiError::bad("a report is JSON with two texts: {\"link\": \"...\", \"reason\": \"...\"}"))?;
    take(&s, &headers, addr, &r)?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "reported": true, "message": THANKS }))).into_response())
}

/// `GET /report`.
pub async fn form(State(s): State<AppState>) -> Response {
    pages::report(&s, StatusCode::OK, None, "", "")
}

/// `POST /report`, from the form. Works without JavaScript.
pub async fn submit_form(State(s): State<AppState>, headers: HeaderMap, addr: Addr, body: Result<Form<Report>, FormRejection>) -> Response {
    let Ok(Form(r)) = body else { return pages::report(&s, StatusCode::BAD_REQUEST, Some("Fill in the link and what is wrong with it."), "", "") };
    match take(&s, &headers, addr, &r) {
        Ok(()) => pages::reported(&s),
        Err(e) => {
            let mut res = pages::report(&s, e.status, Some(&e.message), &r.link, &r.reason);
            if let Some(w) = e.retry_after {
                res.headers_mut().insert("retry-after", w.into());
            }
            res
        }
    }
}
