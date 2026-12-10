//! The read routes of proposed versions and their checks
//! (`clax_store::candidates`;
//! docs/superpowers/specs/2026-12-03-proposed-versions-design.md, "Who
//! sees what").
//!
//! - `GET /api/artifacts/<aid>/candidates`: `{candidates, next_cursor}`, a
//!   page newest first ([`list`]), each [`brief`] with its checks counted.
//! - `GET /api/artifacts/<aid>/candidates/<cid>`: `{candidate}`, its
//!   brief with its `checks`, its `files` (`{path: {content_type, size,
//!   sha256}}`, those withheld left out and counted in `files_withheld`),
//!   whether they are still kept (`files_kept`), and its refusal's
//!   `detail` while kept.
//! - `GET /api/artifacts/<aid>/candidates/<cid>/files/<path>`: one file of
//!   its branch (a published one's: of the version it became), as a
//!   version's raw file is served (`nosniff`, `sandbox`).
//! - `GET /api/artifacts/<aid>/versions/<n>/checks`: `{checks}`, the
//!   version's re-tests on new builds.
//!
//! Whoever reads the artifact's versions reads that a candidate exists,
//! its state, base, proposer and its checks' states and counts. Its files
//! are withheld as a version's are (those it carries as its base
//! withholds them; those it puts when the reader may not see its
//! proposer), and its checks' failing cases and its refusal's detail,
//! which come from the files its proposer wrote, when the reader may not
//! see the proposer. A hosted Clax's gate answers 404 for an artifact out
//! of the caller's reach, as for its versions.

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::CoreError;
use clax_http::agent::Agent;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::state::AppState;
use clax_http::views::thread::VisFor;
use clax_store::candidates::{Candidate, Check, CheckState};
use clax_store::docs::MAX_LIMIT;
use clax_store::threads::DEFAULT_THREAD_PAGE;
use serde_json::{Value, json};

use super::artifacts::path;

/// A candidate as every reader of the artifact's versions may read it:
/// `{id, state, base, version_n, reason, person, created_at, settled_at,
/// url, checks_done, checks_total, files_kept}`.
#[must_use]
pub fn brief(c: &Candidate, checks: &[Check]) -> Value {
    let done = checks
        .iter()
        .filter(|k| k.state != CheckState::Running)
        .count();
    json!({
        "id": c.id, "state": c.state, "base": c.base, "version_n": c.version_n,
        "reason": c.reason, "person": c.person, "created_at": c.created_at,
        "settled_at": c.settled_at,
        "url": format!("/api/artifacts/{}/candidates/{}", c.artifact_id, c.id),
        "checks_done": done, "checks_total": checks.len(),
        "files_kept": c.files_dropped_at.is_none(),
    })
}

/// A check, its failing cases left out unless `failing` (the reader sees
/// who wrote the pack).
fn check_view(k: &Check, failing: bool) -> Value {
    let mut v = json!(k);
    if !failing && let Some(o) = v.as_object_mut() {
        o.insert("failing".into(), json!([]));
        o.insert("failing_withheld".into(), json!(!k.failing.is_empty()));
    }
    v
}

/// The query of [`list`].
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListQuery {
    /// The most candidates answered: [`DEFAULT_THREAD_PAGE`] by default,
    /// at most [`MAX_LIMIT`].
    limit: Option<usize>,
    /// Those proposed before this candidate (the `next_cursor` of the
    /// page before).
    cursor: Option<String>,
    /// Only those still checking or refused with their files kept: what
    /// the version menu shows.
    #[serde(default)]
    kept: bool,
}

/// `GET /api/artifacts/<aid>/candidates[?limit=&cursor=&kept=true]`: a
/// page of the candidates, newest first, and the `next_cursor` to read the
/// next page from (`null` on the last). The page's checks and its
/// candidates' base versions are each read in one query.
pub async fn list(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::CandidatesList>,
    aid: Result<Path<String>, PathRejection>,
    q: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id(&path(aid)?)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let limit = q.limit.unwrap_or(DEFAULT_THREAD_PAGE).clamp(1, MAX_LIMIT);
    let vf = VisFor::of(&a.caller, &s);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let vis = vf.build(st)?;
            let (page, next) = st.candidates_page(&id, q.cursor.as_deref(), limit, q.kept)?;
            let ids: Vec<&str> = page.iter().map(|c| c.id.as_str()).collect();
            let mut checks = st.checks_of_candidates(&ids)?;
            let bases: Vec<u32> = page.iter().map(|c| c.base).collect();
            let bases = st.versions_at(&id, &bases)?;
            let mut out = Vec::with_capacity(page.len());
            for c in &page {
                let checks = checks.remove(&c.id).unwrap_or_default();
                let mut view = brief(c, &checks);
                let (sees, hidden) = vis.filter_candidate(bases.get(&c.base), c);
                if !hidden.is_empty() {
                    view["files_withheld"] = json!(hidden.len());
                }
                // The first case that did not pass, for a refusal's line.
                if sees && let Some(f) = checks.iter().flat_map(|k| k.failing.iter()).next() {
                    view["failing_case"] = json!(f.name);
                }
                out.push(view);
            }
            Ok(json!({"candidates": out, "next_cursor": next}))
        })
        .await?;
    Ok(Json(v))
}

/// `GET /api/artifacts/<aid>/candidates/<cid>`.
pub async fn get(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::CandidateGet>,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, cid) = path(p)?;
    let id = parse_id(&aid)?;
    let vf = VisFor::of(&a.caller, &s);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let c = st
                .candidate(&cid)?
                .filter(|c| c.artifact_id == id.as_str())
                .ok_or(CoreError::NotFound)?;
            let checks = st.candidate_checks(&c.id)?;
            let base = st.get_version(&id, c.base)?;
            let vis = vf.build(st)?;
            let (sees, hidden) = vis.filter_candidate(base.as_ref(), &c);
            let mut view = brief(&c, &checks);
            let files: serde_json::Map<String, Value> = c
                .files
                .iter()
                .filter(|(p, _)| !hidden.contains(p))
                .map(|(p, m)| (p.clone(), json!(m)))
                .collect();
            view["files"] = Value::Object(files);
            view["carried"] = json!(
                c.carried
                    .iter()
                    .filter(|p| !hidden.contains(p))
                    .collect::<Vec<_>>()
            );
            if !hidden.is_empty() {
                view["files_withheld"] = json!(hidden.len());
            }
            view["files_kept"] = json!(c.files_dropped_at.is_none());
            view["detail"] = if sees {
                c.detail.clone().unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            view["checks"] = checks.iter().map(|k| check_view(k, sees)).collect();
            Ok(json!({"candidate": view}))
        })
        .await?;
    Ok(Json(v))
}

/// `GET /api/artifacts/<aid>/candidates/<cid>/files/<path>`.
pub async fn file(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::CandidateFile>,
    p: Result<Path<(String, String, String)>, PathRejection>,
) -> Result<Response, ApiError> {
    let (aid, cid, rel) = path(p)?;
    let id = parse_id(&aid)?;
    let vf = VisFor::of(&a.caller, &s);
    let (bytes, content_type) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let c = st
                .candidate(&cid)?
                .filter(|c| c.artifact_id == id.as_str())
                .ok_or(CoreError::NotFound)?;
            let meta = c.files.get(&rel).ok_or(CoreError::NotFound)?.clone();
            let base = st.get_version(&id, c.base)?;
            let vis = vf.build(st)?;
            let (_, hidden) = vis.filter_candidate(base.as_ref(), &c);
            if hidden.contains(&rel) {
                return Err(CoreError::NotFound);
            }
            // A published candidate's files are its version's now (its
            // branch went with its acceptance).
            let bytes = match c.version_n {
                Some(n) => st.content().read_file(&id, n, &rel).await?,
                None => st.content().read_branch_file(&id, &c.id, &rel).await?,
            }
            .ok_or(CoreError::NotFound)?;
            Ok((bytes, meta.content_type))
        })
        .await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, content_type.as_str()),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CONTENT_SECURITY_POLICY, "sandbox"),
        ],
        Body::from(bytes),
    )
        .into_response())
}

/// `GET /api/artifacts/<aid>/versions/<n>/checks`.
pub async fn version_checks(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::VersionChecks>,
    p: Result<Path<(String, u32)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, n) = path(p)?;
    let id = parse_id(&aid)?;
    let vf = VisFor::of(&a.caller, &s);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let version = st.get_version(&id, n)?.ok_or(CoreError::NotFound)?;
            // The version's packs are its files': their failing cases
            // follow what the reader sees of them.
            let vis = vf.build(st)?;
            let sees = vis.filter_hidden_files(&version).is_empty();
            let checks: Vec<Value> = st
                .version_checks(&id, n)?
                .iter()
                .map(|k| check_view(k, sees))
                .collect();
            Ok(json!({"checks": checks}))
        })
        .await?;
    Ok(Json(v))
}
