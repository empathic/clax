//! The grant graph of a local daemon, for the owner at the terminal
//! ([`clax_store::access_grants`]): what stands, and ending one. A hosted
//! daemon writes no grants yet and answers both 404.

use super::artifacts::path;
use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use clax_http::auth::RequireToken;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use serde_json::{Value, json};

/// `GET /api/access/grants` (the token, by hand: 403 `not_for_agents` for
/// the owner's agents) → `{grants: [{id, granter, receiver, access, event,
/// issued_at, expires_at?, parent?}]}`: every live grant, oldest first.
/// `access` is `"*"` for everything, else an access array. 404 on a hosted
/// daemon.
pub async fn list(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
) -> Result<Json<Value>, ApiError> {
    if s.hosted.is_some() {
        return Err(ApiError::not_found());
    }
    d.refuse_agents()?;
    let grants = s.store_call(|st| st.access_grants()).await?;
    let grants: Vec<Value> = grants
        .into_iter()
        .map(|g| {
            let mut v = json!({
                "id": g.id,
                "granter": g.granter.name(),
                "receiver": g.receiver.name(),
                "access": g.access.to_json(),
                "event": g.event,
                "issued_at": g.issued_at,
            });
            if let Some(at) = g.expires_at {
                v["expires_at"] = json!(at);
            }
            if let Some(parent) = g.parent {
                v["parent"] = json!(parent);
            }
            v
        })
        .collect();
    Ok(Json(json!({ "grants": grants })))
}

/// `DELETE /api/access/grants/{id}` (the token, by hand: 403
/// `not_for_agents` for the owner's agents) → `{revoked: true}`: ends the
/// grant, and every grant derived from it. Its receiver holds less before
/// this answers: a browser session whose grant it was is signed out, and
/// its streams end. 404 `not_found` for a grant that is not live; 400
/// `root_grant` for the install's grant to the owner and `machine_grant`
/// for this machine's own, which no request ends. 404 on a hosted daemon.
pub async fn revoke(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _t: RequireToken,
    audit: clax_http::audit::DeferredAudit,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    if s.hosted.is_some() {
        return Err(ApiError::not_found());
    }
    d.refuse_agents()?;
    let id = path(id)?;
    let revoked = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            st.revoke_access_grant(&ctx, &id)
        })
        .await?;
    if !revoked {
        return Err(ApiError::not_found());
    }
    tracing::info!("revoked a grant");
    Ok(Json(json!({ "revoked": true })))
}
