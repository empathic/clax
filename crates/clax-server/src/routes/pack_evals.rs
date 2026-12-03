//! A pack's evals through the API (the Pack API reference, 7.7;
//! [`crate::pack_evals`]):
//!
//! - `POST /api/artifacts/<id>/packs/<name>/evals` `{cases?, tiers?,
//!   trials?, dry_run?, hash, max_credits}` starts an eval of the pack at
//!   its hash in force: 201 `{eval, plan}`, the eval's state and what it
//!   made (`plan`: `{pack, hash, build, cases: [{name, agent, tiers,
//!   trials, pass}], runs, max_credits}`), and `wait_ms`, the longest a
//!   read of its state waits. With `dry_run`, 200 `{plan}` and
//!   nothing is made: what a start would make and the most it may spend,
//!   said before it is started. A start names that plan's `hash` and
//!   `max_credits` (400 `invalid_request` without them), and is 409
//!   `plan_changed` when the plan it would make now differs.
//! - `GET /api/artifacts/<id>/packs/<name>/evals` lists the pack's evals
//!   kept, newest first: `{evals: [{eval, hash, build, status, by,
//!   created_at, ended_at}]}`.
//! - `GET /api/artifacts/<id>/packs/<name>/evals/<eval>?wait_ms=` answers
//!   `{eval}`, its state; with `wait_ms` (at most the hub's
//!   `serve_wait_ms`, 12 000 by default, which a start's answer names),
//!   once its next trial ends or that time has passed, whichever is first.
//! - `DELETE /api/artifacts/<id>/packs/<name>/evals/<eval>` stops it: each
//!   trial's run that has not ended is cancelled; `{eval}`.
//!
//! **Who may.** The owner's browser and the owner's agents (the daemon's
//! token), on a local daemon: an eval runs the clax author's code with a
//! model and spends credits, and its results show what the pack's agents
//! did. An artifact that does not exist is 404, to anyone; anyone else is
//! then 403 `not_permitted` (a person's agent is refused before, by the
//! route's need, `owner_agents_only`). A hosted daemon, which runs no pack's library, serves none of
//! these routes.
//!
//! **What it costs.** Every trial is a run of the pack's agent, paid for
//! by the owner as their runs are; each is held to its `max_run_credits`
//! (the agent's, within the instance's), so a start's `plan.max_credits`
//! bounds what it may spend. A start whose runs would take the owner past
//! the live runs a person may have (the hub's `runs_per_registration`) is
//! 429 `too_many_runs`.

use super::artifacts::path;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::Agent;
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use serde::Deserialize;
use serde_json::{Value, json};

/// The owner, or the owner's agent: who may run and read evals.
fn owner(caller: &Caller) -> Result<(), ApiError> {
    match caller {
        Caller::Owner { .. } | Caller::OwnerAgent { .. } => Ok(()),
        _ => Err(ApiError::forbidden(
            "not_permitted",
            "only the owner and the owner's agents run a pack's evals",
        )),
    }
}

/// The artifact `aid`, when it exists and the daemon runs packs: 404
/// otherwise.
async fn artifact(s: &AppState, aid: &str) -> Result<ArtifactId, ApiError> {
    let id = ArtifactId::parse(aid).map_err(|_| ApiError::not_found())?;
    if !s.bot.packs {
        return Err(ApiError::not_found());
    }
    let id2 = id.clone();
    s.store_call(move |st| {
        st.get_artifact(&id2)?
            .map(|_| ())
            .ok_or(CoreError::NotFound)
    })
    .await?;
    Ok(id)
}

/// `POST /api/artifacts/<id>/packs/<name>/evals` (see the module docs).
pub async fn start(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::PackEvalsStart>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String)>, PathRejection>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    let (aid, name) = path(p)?;
    let id = artifact(&s, &aid).await?;
    owner(&a.caller)?;
    let ask: crate::pack_evals::Ask = if raw.is_empty() {
        crate::pack_evals::Ask::default()
    } else {
        serde_json::from_slice(&raw)
            .map_err(|e| ApiError::bad_request("invalid_request", e.to_string()))?
    };
    let sender = super::bot::sender_of(&a.caller).ok_or_else(|| {
        ApiError::forbidden("not_permitted", "only the owner runs a pack's evals")
    })?;
    let plan = crate::pack_evals::plan(&s, &id, &name, &sender.person, &ask).await?;
    let planned = plan.view();
    if ask.dry_run {
        return Ok((StatusCode::OK, Json(json!({"plan": planned}))).into_response());
    }
    plan.told(&ask)?;
    let by = super::permissions::by(&a.caller);
    let ctx = s.store_call(move |st| audit.resolve(st)).await?;
    // The eval as its start's transaction left it: once that commits the
    // eval runs, and nothing read after it may answer the start failed.
    let (eval, trials) = crate::pack_evals::start(&s, ctx, &id, plan, &by).await?;
    let view = crate::pack_evals::view(&s, &eval, &trials).await;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "eval": view,
            "plan": planned,
            "wait_ms": crate::pack_evals::max_wait_ms(&s),
        })),
    )
        .into_response())
}

/// `GET /api/artifacts/<id>/packs/<name>/evals`.
pub async fn list(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::PackEvalsList>,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, name) = path(p)?;
    let id = artifact(&s, &aid).await?;
    owner(&a.caller)?;
    let evals = s.store_call(move |st| st.pack_evals_of(&id, &name)).await?;
    Ok(Json(json!({
        "evals": evals.iter().map(|e| json!({
            "eval": e.id, "hash": e.hash, "build": e.build, "status": e.status,
            "by": e.by, "created_at": e.created_at, "ended_at": e.ended_at,
        })).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct WaitQuery {
    #[serde(default)]
    wait_ms: Option<u64>,
}

/// The eval `eid` of pack `name` of `id`: 404 for another's.
async fn eval_of(
    s: &AppState,
    id: &ArtifactId,
    name: &str,
    eid: &str,
) -> Result<clax_store::pack_evals::Eval, ApiError> {
    let (id, name, eid) = (id.clone(), name.to_string(), eid.to_string());
    s.store_call(move |st| {
        st.pack_eval(&eid)?
            .filter(|e| e.artifact_id == id.as_str() && e.pack == name)
            .ok_or(CoreError::NotFound)
    })
    .await
}

/// `GET /api/artifacts/<id>/packs/<name>/evals/<eval>?wait_ms=`.
pub async fn get(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::PackEvalsGet>,
    p: Result<Path<(String, String, String)>, PathRejection>,
    q: Result<Query<WaitQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, name, eid) = path(p)?;
    let id = artifact(&s, &aid).await?;
    owner(&a.caller)?;
    let wait = q
        .map_err(|e| ApiError::bad_request("invalid_request", e.body_text()))?
        .0
        .wait_ms
        .unwrap_or(0)
        .min(crate::pack_evals::max_wait_ms(&s));
    eval_of(&s, &id, &name, &eid).await?;
    let (mut eval, mut trials) = crate::pack_evals::settle(&s, &eid).await?;
    if wait > 0 && trials.iter().any(|t| t.verdict.is_none()) {
        crate::pack_evals::wait_for_next(&s, &trials, Some(wait)).await;
        (eval, trials) = crate::pack_evals::settle(&s, &eid).await?;
    }
    Ok(Json(
        json!({"eval": crate::pack_evals::view(&s, &eval, &trials).await}),
    ))
}

/// `DELETE /api/artifacts/<id>/packs/<name>/evals/<eval>`.
pub async fn cancel(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::PackEvalsCancel>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, name, eid) = path(p)?;
    let id = artifact(&s, &aid).await?;
    owner(&a.caller)?;
    eval_of(&s, &id, &name, &eid).await?;
    let ctx = s.store_call(move |st| audit.resolve(st)).await?;
    crate::pack_evals::cancel(&s, ctx, &eid).await?;
    let (eval, trials) = crate::pack_evals::settle(&s, &eid).await?;
    Ok(Json(
        json!({"eval": crate::pack_evals::view(&s, &eval, &trials).await}),
    ))
}
