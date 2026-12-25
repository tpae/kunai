//! `GET` and `PUT /api/v1/keychain`: passkey-encrypted keychains.
//! See `kunai_core::keychain` for the scheme. The server stores ciphertext
//! and an auth public key; it can neither read nor forge a keychain.
//!
//! `POST /api/v1/passkeys`, `…/add` and `…/remove`: which passkeys hold the
//! seed of one account. The account's key signs, and to be added the passkey
//! signs too. Whoever has the seed can so take away a passkey that is lost,
//! from any device. What the server learns: that these belong together.

use crate::api::{client_ip, now};
use crate::error::{ApiError, ApiResult};
use crate::repo::signed_command;
use crate::state::AppState;
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use kunai_core::cids::{Cid, raw_cid};
use kunai_core::keychain::{KeychainPut, MAX_CREDENTIAL, verify_get};
use kunai_core::util::{b64url, from_b64url};
use kunai_core::wire::CommandBody;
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
    s.db.read()
        .query_row("SELECT auth_key, data, version FROM keychains WHERE credential = ?1", [cred], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(ApiError::internal)
}

/// The keychain of the passkey that signed this request: its credential, data
/// and version. Headers: `Kunai-Credential` (base64url credential ID),
/// `Kunai-Time` (Unix seconds), `Kunai-Signature` (base64url Ed25519 signature).
fn signed_by_passkey(s: &AppState, headers: &HeaderMap) -> ApiResult<(String, Vec<u8>, u64)> {
    let cred = from_b64url(header(headers, "kunai-credential")?)?;
    if cred.is_empty() || cred.len() > MAX_CREDENTIAL {
        return Err(ApiError::bad("bad credential"));
    }
    let ts: u64 = header(headers, "kunai-time")?.parse().map_err(|_| ApiError::bad("bad time"))?;
    let sig = from_b64url(header(headers, "kunai-signature")?)?;
    let cred_s = b64url(&cred);
    // Unknown credential and bad signature look the same, so the endpoint
    // does not reveal which credential ids exist.
    let Some((auth, data, version)) = row(s, &cred_s)? else {
        return Err(unauthorized());
    };
    let auth: [u8; 32] = auth.try_into().map_err(|_| ApiError::internal("stored auth key"))?;
    verify_get(&auth, &cred, ts, &sig, now()).map_err(|_| unauthorized())?;
    Ok((cred_s, data, version))
}

pub async fn get(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::api::limit_ip(&s, &ip)?;
    let (_, data, version) = signed_by_passkey(&s, &headers)?;
    Ok(Json(json!({ "data": b64url(&data), "version": version })).into_response())
}

/// How many passkeys an account is told of, and may have.
const MAX_PASSKEYS: usize = 50;

/// The account's passkeys, oldest first: credential and when it was made.
fn of_account(s: &AppState, account: &str) -> ApiResult<Vec<(String, u64)>> {
    let db = s.db.read();
    let mut q = db.prepare_cached("SELECT credential, created FROM keychains WHERE account = ?1 ORDER BY created, rowid").map_err(ApiError::internal)?;
    let rows = q.query_map([account], |r| Ok((r.get(0)?, r.get(1)?))).map_err(ApiError::internal)?;
    rows.collect::<Result<_, _>>().map_err(ApiError::internal)
}

/// The account that signed `body` for `op`, and the credential's hash.
fn signed_by_account(s: &AppState, body: &[u8], op: &str) -> ApiResult<(String, Option<Cid>)> {
    let (account, cmd) = signed_command(s, &CommandBody::decode(body)?.command, op)?;
    crate::api::limit_pin(s, &account)?;
    Ok((account.to_string(), cmd.target))
}

/// Body: the account's signed command `passkeys`.
pub async fn list(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::api::limit_ip(&s, &ip)?;
    let (account, _) = signed_by_account(&s, &body, "passkeys")?;
    let found: Vec<_> = of_account(&s, &account)?.into_iter().map(|(credential, created)| json!({ "credential": credential, "created": created })).collect();
    Ok(Json(json!({ "passkeys": found })).into_response())
}

/// Body: the account's signed command `passkey-add` for the credential that
/// the headers, which are those of `get`, name and prove.
pub async fn add(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::api::limit_ip(&s, &ip)?;
    let (account, target) = signed_by_account(&s, &body, "passkey-add")?;
    let (cred, _, _) = signed_by_passkey(&s, &headers)?;
    if target != Some(raw_cid(&from_b64url(&cred)?)) {
        return Err(ApiError::bad("the command names another passkey"));
    }
    if of_account(&s, &account)?.len() >= MAX_PASSKEYS {
        return Err(ApiError::conflict("this account has as many passkeys as it can have", json!({ "max": MAX_PASSKEYS })));
    }
    let changed =
        s.db.conn()
            .execute("UPDATE keychains SET account = ?2 WHERE credential = ?1 AND (account IS NULL OR account = ?2)", params![cred, account])
            .map_err(ApiError::internal)?;
    if changed == 0 {
        return Err(ApiError::conflict("this passkey holds the key of another account", json!({})));
    }
    Ok(Json(json!({ "added": true })).into_response())
}

/// Body: the account's signed command `passkey-remove`. The sealed seed under
/// that passkey is deleted; the passkey itself stays where its owner has it,
/// and opens nothing here.
pub async fn remove(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::api::limit_ip(&s, &ip)?;
    let (account, target) = signed_by_account(&s, &body, "passkey-remove")?;
    let target = target.ok_or_else(|| ApiError::bad("the command names no passkey"))?;
    let all = of_account(&s, &account)?;
    let hit = all.iter().find(|(c, _)| from_b64url(c).is_ok_and(|c| raw_cid(&c) == target));
    let Some((cred, _)) = hit else {
        return Err(ApiError::not_found("passkey"));
    };
    let _g = s.locks.lock(format!("keychain:{cred}")).await;
    s.db.conn().execute("DELETE FROM keychains WHERE credential = ?1 AND account = ?2", params![cred, account]).map_err(ApiError::internal)?;
    Ok(Json(json!({ "removed": true, "left": of_account(&s, &account)?.len() })).into_response())
}

/// Body: a DAG-CBOR `KeychainPut`. Version 0 creates; otherwise the version
/// must equal the stored one (compare-and-swap) and is incremented.
pub async fn put(State(s): State<AppState>, headers: HeaderMap, addr: Option<Extension<ConnectInfo<SocketAddr>>>, body: Bytes) -> ApiResult<Response> {
    let ip = client_ip(&s, &headers, addr.map(|a| (a.0).0));
    crate::api::limit_ip(&s, &ip)?;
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
            // Each is kept for good, and a passkey can be made up.
            s.limits.new_keychains.take(&ip).map_err(|w| ApiError::too_many("rate_limited", "too many new passkeys from this address today", w))?;
            s.db.conn()
                .execute(
                    "INSERT INTO keychains (credential, auth_key, data, version, updated, created) VALUES (?1, ?2, ?3, 1, ?4, ?4)",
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
                .execute("UPDATE keychains SET data = ?2, version = ?3, updated = ?4 WHERE credential = ?1", params![cred, p.data, version + 1, now()])
                .map_err(ApiError::internal)?;
            Ok(Json(json!({ "version": version + 1 })).into_response())
        }
    }
}
