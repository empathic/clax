//! `GET /api/artifacts/<id>/packs` → `{version, environment, packs}`: a
//! clax's packs, as the shell's Inspect page shows them. A pack is part of
//! the clax's source; this read says what its files declare and what this
//! build of Clax knows of it.
//!
//! `packs` holds, first, each pack of the current version, in name order:
//! `{name, hash, version, current: true, runs, clax_pack, data, tests,
//! needs, operations, depends_on, agents, files}`; then each pack hash of an
//! earlier version that an unended run started with and still uses:
//! `{name, hash, version, current: false, runs, files}`, `version` the
//! newest version that carried it.
//!
//! - `runs`: how many unended ClaxBot runs on the clax started with that
//!   hash (`clax_store::Store::pinned_packs`).
//! - `tests`: `{build, status, passed, total, binds, why}`, its
//!   cases' result on this build (`status` `passed`, `failed`,
//!   `inconclusive`, or `null` when none ran here yet),
//!   `binds` whether a new run binds it on this build, asked as a
//!   start asks it (`Store::pack_bindable`, which starts the tests of a
//!   hash with no result here, once), and `why` the code a start is refused
//!   with when it does not (`tests_failed`, `tests_inconclusive`).
//! - `operations`: `[{name, access, waits, answered_by}]`, `answered_by`
//!   `library` or `page`; `depends_on`: `[{name, hash, operations}]`, the
//!   packs its library calls at the hashes the version carries; `files`:
//!   the text of each of its files but `cases/`, by path from the pack's
//!   directory (agents and skills are read from them).
//! - `agents`: `[{name, words_by}]`, each agent of the pack in name order
//!   with who last wrote its words (its agent file, and its words file
//!   when it names one): `{version, kind, run?}`, the version that last
//!   changed either file and who published it, `kind` `person` (no agent
//!   session), `agent` (a person's agent, through its session) or
//!   `claxbot` (a ClaxBot run, `run` its ID); `null` when not known
//!   (`clax_store::Store::files_written_by`).
//! - `environment`: what this Clax allows a run of any agent, `{tiers,
//!   max_steps, max_run_credits, max_run_minutes}`.
//!
//! Who may: whoever may read the clax (as `GET /api/artifacts/<id>/runs`:
//! anyone who reads it, and an admin of a local daemon; 404 to anyone
//! else, as for no clax): everything here is read from files such a reader
//! may read. Agents get 403 `not_for_agents`, no credential 401.

use super::artifacts::path;
use super::bot::{reads_artifact, sees_instance_failures};
use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_store::Store;
use serde_json::{Value, json};

/// `GET /api/artifacts/<id>/packs` (see the [module docs](self)).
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
    let v = s
        .store_call_async(move |st| async move {
            st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let admin = !hosted && sees_instance_failures(&st, &caller)?;
            if !admin && !reads_artifact(&st, hosted, &caller, id.as_str(), live)? {
                return Err(CoreError::NotFound);
            }
            view(&st, &id).await
        })
        .await?;
    Ok(Json(v))
}

async fn view(st: &Store, id: &ArtifactId) -> clax_core::Result<Value> {
    let a = st.get_artifact(id)?.ok_or(CoreError::NotFound)?;
    let n = a.current_version;
    let carried = st.version_packs(id, n)?;
    let pinned = st.pinned_packs(id)?;
    let runs_of = |name: &str, hash: &str| {
        pinned
            .get(&(name.to_string(), hash.to_string()))
            .copied()
            .unwrap_or(0)
    };
    let checked = if carried.is_empty() {
        None
    } else {
        Some(crate::packs::check_version(st, id, n).await?)
    };
    let mut packs = Vec::new();
    for p in &carried {
        let mut v = json!({
            "name": p.name, "hash": p.hash, "version": n, "current": true,
            "runs": runs_of(&p.name, &p.hash),
            "clax_pack": p.clax_pack, "data": p.data,
            "tests": tests_of(st, id, n, p)?,
        });
        if let Some((report, files)) = checked.as_deref() {
            let texts = crate::packs::pack_texts(&p.name, files);
            if let Some(pack) = report.valid.iter().find(|x| x.name == p.name) {
                v["needs"] = crate::packs::needs_of(&texts);
                v["operations"] = json!(operations(pack));
                v["depends_on"] = depends_on(pack, report);
                v["agents"] = agents(st, id, n, pack)?;
            }
            v["files"] = json!(texts);
        }
        packs.push(v);
    }
    for ((name, hash), runs) in &pinned {
        if carried.iter().any(|p| p.name == *name && p.hash == *hash) {
            continue;
        }
        let Some(at) = st.pack_at(id, name, hash)? else {
            continue;
        };
        let files = st.pack_text(hash)?.map(|t| t.files).unwrap_or_default();
        packs.push(json!({
            "name": name, "hash": hash, "version": at.version, "current": false,
            "runs": runs, "files": files,
        }));
    }
    let env = crate::agent_runs::environment(&clax_bot::RunSettings::from_store(st)?);
    Ok(json!({
        "version": n,
        "packs": packs,
        "environment": {
            "tiers": env.tiers.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
            "max_steps": env.max_steps,
            "max_run_credits": env.max_run_credits,
            "max_run_minutes": env.max_run_minutes,
        },
    }))
}

/// The packs `pack`'s library calls, each at the hash `report` reads for
/// it (`null` when the version carries none valid), with the operations
/// `needs.packs` names.
fn depends_on(pack: &clax_pack::ValidPack, report: &clax_pack::Report) -> Value {
    pack.manifest
        .packs
        .iter()
        .map(|(dep, ops)| {
            let hash = report
                .valid
                .iter()
                .find(|p| p.name == *dep)
                .map(|p| p.hash.to_string());
            json!({"name": dep, "hash": hash, "operations": ops})
        })
        .collect()
}

/// What this build of Clax knows of `p`'s tests, a pack of `id`'s current
/// version `n` (`clax_store::pack_tests`), and whether a new run binds it
/// here, as a start asks it (`Store::pack_bindable`): a pack with no result
/// on this build has its tests started in the background, once, as a start
/// would start them.
fn tests_of(
    st: &Store,
    id: &ArtifactId,
    n: u32,
    p: &clax_core::packs::VersionPack,
) -> clax_core::Result<Value> {
    // The build the installed check reads, as a start does.
    let build = crate::pack_tests::kept_build(st);
    let result = st.pack_test_result(&p.hash, &p.clax_pack, &build)?;
    let binds = st.pack_bindable(id, n, p)?;
    Ok(json!({
        "build": build,
        "status": result.as_ref().map(|r| r.status),
        "passed": result.as_ref().map(|r| r.report["passed"].clone()),
        "total": result.as_ref().map(|r| r.report["total"].clone()),
        "binds": binds.binds(),
        "why": binds.code(),
    }))
}

/// Each agent of `pack`, a pack of `id`'s version `n`, in name order:
/// `{name, words_by}`, who last wrote its words
/// (`crate::agent_runs::words_by`).
fn agents(
    st: &Store,
    id: &ArtifactId,
    n: u32,
    pack: &clax_pack::ValidPack,
) -> clax_core::Result<Value> {
    let groups: Vec<Vec<String>> = pack
        .agents
        .iter()
        .map(|(name, a)| crate::agent_runs::words_paths(&pack.name, name, &a.words))
        .collect();
    let by = crate::agent_runs::words_by(st, id, n, &groups)?;
    Ok(pack
        .agents
        .keys()
        .zip(by)
        .map(|(name, w)| json!({"name": name, "words_by": w}))
        .collect())
}

fn operations(pack: &clax_pack::ValidPack) -> Vec<Value> {
    pack.surface
        .operations()
        .map(|o| {
            let below = o.name.split_once('.').map_or(o.name, |(_, b)| b);
            let by = if pack.answerers.page.contains(below) {
                "page"
            } else {
                "library"
            };
            json!({"name": o.name, "access": o.op.access.tag(), "waits": o.op.waits,
                   "answered_by": by})
        })
        .collect()
}
