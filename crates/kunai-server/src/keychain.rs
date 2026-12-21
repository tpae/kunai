//! `GET` and `PUT /api/v1/keychain`: passkey-encrypted keychains.
//! See `kunai_core::keychain` for the scheme. The server stores ciphertext
//! and an auth public key; it can neither read nor forge a keychain.

use crate::api::{client_ip, now};
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kunai_core::keychain::{KeychainPut, MAX_CREDENTIAL, verify_get};
use kunai_core::util::{b64url, from_b64url};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use std::net::SocketAddr;

fn unauthorized() -> ApiError {
    ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", "keychain request not signed by this passkey")
}

fn header<'a>(h: &'a HeaderMap, k: &str) -> ApiResult<&'a str> {
    h.get(k).and_then(|v| v.to_str().ok()).ok_or_else(|| ApiError::bad(format!("missing {k} header")))
}

fn row(s: &AppState, cred: &str) -> ApiResult<Option<(Vec<u8>, Vec<u8>, u64)>> {
    Ok(s.db
        .conn()
        .query_row("SELECT auth_key, data, version FROM keychains WHERE credential = ?1", [cred], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(ApiError::internal)?)
}

/// Headers: `Kunai-Credential` (base64url credential ID), `Kunai-Time`
/// (Unix seconds), `Kunai-Signature` (base64url Ed25519 signature).
pub async fn get(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    if !s.limits.ip.take(&ip) {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "slow down"));
    }
    let cred_s = header(&headers, "kunai-credential")?;
    let cred = from_b64url(cred_s)?;
    if cred.is_empty() || cred.len() > MAX_CREDENTIAL {
        return Err(ApiError::bad("bad credential"));
    }
    let ts: u64 = header(&headers, "kunai-time")?.parse().map_err(|_| ApiError::bad("bad time"))?;
    let sig = from_b64url(header(&headers, "kunai-signature")?)?;
    let cred_s = b64url(&cred);
    // Unknown credential and bad signature look the same, so the endpoint
    // does not reveal which credential ids exist.
    let Some((auth, data, version)) = row(&s, &cred_s)? else {
        return Err(unauthorized());
    };
    let auth: [u8; 32] = auth.try_into().map_err(|_| ApiError::internal("stored auth key"))?;
    verify_get(&auth, &cred, ts, &sig, now()).map_err(|_| unauthorized())?;
    Ok(Json(json!({ "data": b64url(&data), "version": version })).into_response())
}

/// Body: a DAG-CBOR `KeychainPut`. Version 0 creates; otherwise the version
/// must equal the stored one (compare-and-swap) and is incremented.
pub async fn put(
    State(s): State<AppState>,
    headers: HeaderMap,
    addr: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Bytes,
) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    if !s.limits.ip.take(&ip) {
        return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "slow down"));
    }
    let p = KeychainPut::decode_verified(&body, now()).map_err(|e| match e {
        kunai_core::Error::Signature(_) => unauthorized(),
        e => e.into(),
    })?;
    let cred = b64url(&p.credential);
    let _g = s.locks.lock(format!("keychain:{cred}")).await;
    match row(&s, &cred)? {
        None => {
            if p.version != 0 {
                return Err(ApiError::not_found("keychain"));
            }
            s.db.conn()
                .execute(
                    "INSERT INTO keychains (credential, auth_key, data, version, updated) VALUES (?1, ?2, ?3, 1, ?4)",
                    params![cred, p.auth_key, p.data, now()],
                )
                .map_err(ApiError::internal)?;
            Ok((StatusCode::CREATED, Json(json!({ "version": 1 }))).into_response())
        }
        Some((auth, _, version)) => {
            if auth != p.auth_key {
                return Err(unauthorized());
            }
            if p.version != version {
                return Err(ApiError::conflict("the keychain changed; fetch it and retry", json!({ "version": version })));
            }
            s.db.conn()
                .execute(
                    "UPDATE keychains SET data = ?2, version = ?3, updated = ?4 WHERE credential = ?1",
                    params![cred, p.data, version + 1, now()],
                )
                .map_err(ApiError::internal)?;
            Ok(Json(json!({ "version": version + 1 })).into_response())
        }
    }
}
