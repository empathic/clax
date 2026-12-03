//! `GET /api/artifacts/<id>/runs` → `{runs}`: every ClaxBot run on a clax
//! that the caller may see, of every kind, newest first, without steps:
//! what the shell's Inspect page lists.
//!
//! Each run is shown as `GET /api/bot/runs?artifact=` shows it
//! ([`super::bot::run_view`]), with `origin`, what started it: `thread`
//! (threads sent to ClaxBot), `brief` (a new artifact's brief), `agent` (a
//! run of one of the clax's agents), `page` (such a run started by the
//! clax's page through the `bot` capability), `eval` (a trial of an eval of
//! one of its packs, which has no artifact of its own) or `other` (a run of
//! a host's kind bound into the clax); `agent`, the agent of an `agent`,
//! `page` or `eval` run (`<pack>/<agent>`, or a variant's path; `null` for
//! any other, and to an overseer); and `eval`, an eval trial's eval ID
//! (`null` for any other).
//!
//! Who may: the list is the caller's who may list the clax's runs on `GET
//! /api/bot/runs?artifact=` (anyone who reads the clax, and an admin of a
//! local daemon; 404 to anyone else, as for no clax), and holds each run
//! that route and `GET /api/bot/runs/<id>` would show them: a thread's or
//! a brief's run to every such caller; a run of the clax's agents, from a
//! page or not, and an eval's trial, only to the person it acts for and to
//! admins ([`super::bot::run_access`]); an admin of a hosted daemon who
//! does not reach the clax sees no list at all. Agents get 403
//! `not_for_agents`, no credential 401.

use super::artifacts::path;
use super::bot::{
    RunAccess, for_overseer, is_agent_run, reads_artifact, run_access, run_view,
    run_without_instance_failure, sees_instance_failures,
};
use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_store::Store;
use clax_store::bot_runs::{EVAL_STARTED_BY, RequestKind, Run, agent_started_by};
use clax_store::credits::KeySource;
use serde_json::{Value, json};

/// The most runs the list holds, of every kind together.
pub const RUNS_LISTED: usize = 100;
/// The most runs read of the clax's own (`bot_runs.artifact_id`), and of
/// each of its evals.
const RUNS_READ: u32 = 100;

/// What started a run, as the list says it, with its agent and its eval.
struct Origin {
    origin: &'static str,
    agent: Option<String>,
    eval: Option<String>,
}

/// What started `run` (see the module documentation).
fn origin_of(st: &Store, aid: &str, run: &Run) -> clax_core::Result<Origin> {
    let plain = |origin| Origin {
        origin,
        agent: None,
        eval: None,
    };
    match run.request {
        RequestKind::Thread => return Ok(plain("thread")),
        RequestKind::Brief => return Ok(plain("brief")),
        RequestKind::Other => {}
    }
    let started_by = st.run_origin(&run.id)?.and_then(|(by, _)| by);
    let Some(by) = started_by else {
        return Ok(plain("other"));
    };
    if let Some(eval) = by.strip_prefix(EVAL_STARTED_BY) {
        return Ok(Origin {
            origin: "eval",
            agent: agent_of(st, run)?,
            eval: Some(eval.to_string()),
        });
    }
    if by == agent_started_by(aid) {
        return Ok(Origin {
            origin: if started_by_page(st, run)? {
                "page"
            } else {
                "agent"
            },
            agent: agent_of(st, run)?,
            eval: None,
        });
    }
    Ok(plain("other"))
}

/// The agent of a run of a pack's agent.
fn agent_of(st: &Store, run: &Run) -> clax_core::Result<Option<String>> {
    super::agent_runs::agent_of(st, run)
}

/// Whether the clax's page started `run` (its pack binding names the
/// page's registration).
fn started_by_page(st: &Store, run: &Run) -> clax_core::Result<bool> {
    Ok(st
        .run_as_made(&run.id)?
        .and_then(|(_, made)| made.bindings().ok())
        .is_some_and(|b| {
            b.all()
                .iter()
                .any(|b| clax_bot::library::started_by_page(b.scope()).is_some())
        }))
}

/// The runs of clax `id` and of its evals, newest first, at most
/// [`RUNS_LISTED`].
fn runs_of(st: &Store, id: &ArtifactId) -> clax_core::Result<Vec<Run>> {
    let mut runs = st.runs_for_artifact(id.as_str(), RUNS_READ)?;
    for eval in st.pack_evals_of_artifact(id)? {
        runs.extend(st.runs_started_by(&format!("{EVAL_STARTED_BY}{}", eval.id), RUNS_READ)?);
    }
    runs.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
    runs.dedup_by(|a, b| a.id == b.id);
    runs.truncate(RUNS_LISTED);
    Ok(runs)
}

/// `GET /api/artifacts/<id>/runs` (see the module documentation).
pub async fn list(
    State(s): State<AppState>,
    d: DeniedToGrants,
    p: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let caller = d.caller(&s).await?;
    if caller.is_agent() {
        return Err(clax_http::auth::not_for_agents());
    }
    if matches!(caller, Caller::Anonymous) {
        return Err(ApiError::unauthorized());
    }
    let id = ArtifactId::parse(&path(p)?).map_err(|_| ApiError::not_found())?;
    let live = s.live_ids.contains(id.as_str());
    let hosted = s.hosted.is_some();
    let binds = super::bot_joins::hosts_bind(&s.bot, hosted);
    let v = s
        .store_call(move |st| {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let sees_failures = sees_instance_failures(st, &caller)?;
            let admin = !hosted && sees_failures;
            if !admin && !reads_artifact(st, hosted, &caller, id.as_str(), live)? {
                return Err(CoreError::NotFound);
            }
            let mut shown = Vec::new();
            for r in runs_of(st, &id)? {
                let o = origin_of(st, id.as_str(), &r)?;
                // A thread's, a brief's or a host's run is shown to every
                // reader of the clax; a run of its agents or of its evals
                // only to whoever `run_access` lets see it.
                let access = if o.origin == "eval" || is_agent_run(st, &r)? {
                    match run_access(st, hosted, live, &caller, &r) {
                        Ok(a) => Some(a),
                        Err(CoreError::NotFound) => continue,
                        Err(e) => return Err(e),
                    }
                } else {
                    None
                };
                let mut v = run_view(st, &r)?;
                let overseer = access == Some(RunAccess::Overseer);
                if overseer {
                    for_overseer(&mut v);
                }
                if !sees_failures {
                    run_without_instance_failure(&mut v, r.key_source == KeySource::Instance);
                }
                if super::bot_joins::hides_hosts(st, binds, &r.id)?
                    && run_access(st, hosted, live, &caller, &r)
                        .map_or(true, RunAccess::reads_as_reader)
                {
                    super::bot_joins::run_for_reader_of_hosts(&mut v);
                }
                v["origin"] = json!(o.origin);
                v["agent"] = json!(if overseer { None } else { o.agent });
                v["eval"] = json!(o.eval);
                shown.push(v);
            }
            Ok(json!({"runs": shown}))
        })
        .await?;
    Ok(Json(v))
}
