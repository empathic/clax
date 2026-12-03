//! A pack's evals through the API (the Pack API reference, 7.7;
//! [`crate::pack_evals`]):
//!
//! - `POST /api/artifacts/<id>/packs/<name>/evals` `{cases?, tiers?,
//!   trials?, dry_run?, hash, max_credits}` starts an eval of the pack at
//!   the hash the current version carries: 201 `{eval, plan}`, the eval's state and what it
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
//! **Who may.** Who answers for the clax, and their agents: an eval runs
//! the clax author's code with a model and spends credits, and its results
//! show what the pack's agents did. On a person's own Clax that is the
//! owner's browser and the owner's agents (the daemon's token); on a hosted
//! one whoever administers the clax (`clax_http::agent::administers`: its
//! maker, who stands there where the owner stands on their own Clax, and
//! the maker's agents; the instance's admin only at a page they made). An
//! artifact that does not exist is 404, to anyone, as is one on a hosted
//! Clax the caller does not read; anyone else is then 403 `not_permitted`.
//! Every native daemon serves these routes, and the Worker too, which
//! settles its evals from its alarm (`crate::pack_evals::settle_due`).
//!
//! **What it costs.** Every trial is a run of the pack's agent, paid for
//! by its starter as their runs are (on a hosted Clax from their credits);
//! each is held to its `max_run_credits` (the agent's, within the
//! instance's), so a start's `plan.max_credits` bounds what it may spend.
//! A start whose runs would take its starter past the live runs a person
//! may have (the hub's `runs_per_registration`) is 429 `too_many_runs`.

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

/// The artifact `aid`, when it exists, the daemon runs packs and `caller`
/// may run and read its evals (the module docs, "Who may"): 404 for none
/// (and on a hosted Clax for one `caller` does not read), else 403
/// `not_permitted` for a caller who does not answer for it.
async fn artifact(s: &AppState, caller: &Caller, aid: &str) -> Result<ArtifactId, ApiError> {
    let id = ArtifactId::parse(aid).map_err(|_| ApiError::not_found())?;
    if !s.bot.packs {
        return Err(ApiError::not_found());
    }
    let (id2, who) = (id.clone(), caller.clone());
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    s.store_call(move |st| {
        st.get_artifact(&id2)?.ok_or(CoreError::NotFound)?;
        let answers = if hosted {
            clax_http::agent::administers(st, &who, id2.as_str(), true)?
        } else {
            matches!(who, Caller::Owner { .. } | Caller::OwnerAgent { .. })
        };
        if answers {
            return Ok(());
        }
        // An agent's need read its right at the clax already.
        if hosted
            && !who.is_agent()
            && !super::bot::reads_artifact(st, hosted, &who, id2.as_str(), live)?
        {
            return Err(CoreError::NotFound);
        }
        Err(CoreError::invalid(
            "not_permitted",
            "only who answers for this clax (its owner, or on a hosted Clax its maker) and \
             their agents run its packs' evals",
        ))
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
    let id = artifact(&s, &a.caller, &aid).await?;
    let ask: crate::pack_evals::Ask = if raw.is_empty() {
        crate::pack_evals::Ask::default()
    } else {
        serde_json::from_slice(&raw)
            .map_err(|e| ApiError::bad_request("invalid_request", e.to_string()))?
    };
    let sender = super::bot::sender_of(&a.caller).ok_or_else(|| {
        ApiError::forbidden(
            "not_permitted",
            "only who answers for this clax and their agents run its packs' evals",
        )
    })?;
    // A dry run records nothing; a start's refusal is its starter's.
    let ctx = if ask.dry_run {
        None
    } else {
        Some(s.store_call(move |st| audit.resolve(st)).await?)
    };
    let plan = clax_rt::sendable(crate::pack_evals::plan(
        &s,
        ctx.as_ref(),
        &id,
        &name,
        &sender.person,
        &ask,
    ))
    .await?;
    let planned = plan.view();
    let Some(ctx) = ctx else {
        return Ok((StatusCode::OK, Json(json!({"plan": planned}))).into_response());
    };
    plan.told(&ask)?;
    let by = super::permissions::by(&a.caller);
    // The eval as its start's transaction left it: once that commits the
    // eval runs, and nothing read after it may answer the start failed.
    let (eval, trials) =
        clax_rt::sendable(crate::pack_evals::start(&s, ctx, &id, plan, &by)).await?;
    let view = clax_rt::sendable(crate::pack_evals::view(&s, &eval, &trials)).await;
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
    let id = artifact(&s, &a.caller, &aid).await?;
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
    let id = artifact(&s, &a.caller, &aid).await?;
    let wait = q
        .map_err(|e| ApiError::bad_request("invalid_request", e.body_text()))?
        .0
        .wait_ms
        .unwrap_or(0)
        .min(crate::pack_evals::max_wait_ms(&s));
    eval_of(&s, &id, &name, &eid).await?;
    let (mut eval, mut trials) = clax_rt::sendable(crate::pack_evals::settle(&s, &eid)).await?;
    if wait > 0 && trials.iter().any(|t| t.verdict.is_none()) {
        clax_rt::sendable(crate::pack_evals::wait_for_next(&s, &trials, Some(wait))).await;
        (eval, trials) = clax_rt::sendable(crate::pack_evals::settle(&s, &eid)).await?;
    }
    Ok(Json(
        json!({"eval": clax_rt::sendable(crate::pack_evals::view(&s, &eval, &trials)).await}),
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
    let id = artifact(&s, &a.caller, &aid).await?;
    eval_of(&s, &id, &name, &eid).await?;
    let ctx = s.store_call(move |st| audit.resolve(st)).await?;
    clax_rt::sendable(crate::pack_evals::cancel(&s, ctx, &eid)).await?;
    let (eval, trials) = clax_rt::sendable(crate::pack_evals::settle(&s, &eid)).await?;
    Ok(Json(
        json!({"eval": clax_rt::sendable(crate::pack_evals::view(&s, &eval, &trials)).await}),
    ))
}
