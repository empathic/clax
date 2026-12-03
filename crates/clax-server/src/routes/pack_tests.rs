//! "Publish anyway" ([`clax_store::pack_tests`]; the Pack API reference,
//! 9.2): the person who answers for a clax accepts the undecided tests of
//! one pack hash on this build of Clax, and a version of the clax that
//! carries the hash then passes the tests.
//!
//! - `PUT /api/artifacts/<id>/pack-tests/<hash>` (no body): accepts them;
//!   `{accepted: {hash, build, by, accepted_at}}`. 400 `invalid_args` for a
//!   malformed hash; 409 `not_inconclusive`
//!   when the result kept for the hash on this build is `passed` or
//!   `failed`, or no result is kept (a hosted daemon runs no pack's tests,
//!   so none is ever kept there).
//!
//! Who may: those who approve the artifact's packs, refused as those
//! routes refuse (`crate::routes::permissions`: 403 `not_for_agents`,
//! `not_for_pages`, `admin_only`; 403 `forbidden_origin` from another
//! origin); 404 for an unknown artifact. It is recorded as
//! `artifact.update` with `fields.pack_tests: {hash, build, accept: true,
//! by}`. It is a decision about the hash, never an argument of a publish:
//! no agent, page or publisher passes a suite nobody looked at.

use super::permissions::{approver, by};
use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use clax_core::CoreError;
use clax_core::audit::AuditCtx;
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use serde_json::{Value, json};

/// The build this daemon keeps its packs' test results under; `None` where
/// no pack's tests run (the Worker).
fn build() -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Some(crate::pack_tests::daemon_build())
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

/// `PUT /api/artifacts/<id>/pack-tests/<hash>`: accepts, for the artifact,
/// the undecided tests of `hash` on this build (see the [module
/// docs](self)).
pub async fn accept(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    headers: HeaderMap,
    audit: AuditCtx,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (aid, hash) = p.map(|Path(p)| p).map_err(|_| ApiError::not_found())?;
    let id = parse_id(&aid)?;
    if !clax_core::packs::VersionPack::hash_ok(&hash) {
        return Err(ApiError::bad_request(
            "invalid_args",
            "a pack hash is sha256: and 64 lowercase hex digits",
        ));
    }
    let caller = approver(&s, &d, &headers, &id).await?;
    let by = by(&caller);
    let Some(build) = build() else {
        return Err(ApiError::from(CoreError::invalid(
            clax_store::pack_tests::CODE_NOT_INCONCLUSIVE,
            "this Clax runs no pack's tests, so none is undecided here",
        )));
    };
    let v = s
        .store_call(move |st| {
            let accepted = st.accept_pack_tests(&audit, &id, &hash, &build, &by)?;
            Ok(json!({ "accepted": accepted }))
        })
        .await?;
    Ok(Json(v))
}
