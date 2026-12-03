//! Approvals of a clax's packs ([`clax_store::pack_approvals`]; the Pack
//! API reference, 9.1): what the current version's packs are, and the
//! approval and withdrawal of one, pinned by hash.
//!
//! - `GET /api/artifacts/<id>/pack-approvals`: each pack the current
//!   version carries, with its hash, its state, the hash of it in force,
//!   its approvals, `needs`, operations, texts and what changed since the
//!   hash last approved.
//! - `PUT /api/artifacts/<id>/pack-approvals/<name>` `{version, hash,
//!   thread_ops?}`: approves the pack at the hash the current version
//!   carries, which the body names, so nobody approves a text they were not
//!   shown.
//! - `DELETE /api/artifacts/<id>/pack-approvals/<name>`: withdraws every
//!   hash of the pack.
//!
//! Who may: those who approve the artifact's capabilities, refused as
//! those routes refuse (`crate::routes::permissions`: 403
//! `not_for_agents`/`forbidden`, `not_for_pages`, `admin_only`; on the two
//! writes 403 `forbidden_origin`); 404 for an unknown artifact. A change
//! publishes [`Event::Permissions`]. Where the store has no version check
//! (`crate::packs::install`), no version carries a pack (its store
//! refuses them, `packs_unavailable`), so the read lists none and an
//! approval is 409 `stale_version`.

use super::permissions::{aid_of, approver, by};
use crate::packs::{needs_of, thread_default};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use clax_core::audit::AuditCtx;
use clax_core::{ArtifactId, CoreError, Event};
use clax_http::agent::DeniedToGrants;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::Store;
use serde::Deserialize;
use serde_json::{Value, json};

/// `GET /api/artifacts/<id>/pack-approvals`: `{version, packs: [{name,
/// hash, clax_pack, data, state, in_force, approvals, needs, operations,
/// thread_default, depends_on, texts, changes, tests}]}`, one for each pack the current
/// version carries, in name order. `state` is the state of `hash`
/// (`waiting`, `in_force`, `serving` or `withdrawn`); `in_force` the hash
/// of the pack in force, or `null`; `approvals` every approval of the
/// pack, withdrawn ones too, each with the `state` of its hash (so a hash
/// approved and not in force, `serving`, can be seen); `operations` `[{name, access, waits,
/// answered_by}]`; `thread_default` the library's reads that do not wait,
/// which an approval brings to thread runs when it names none;
/// `depends_on` `[{name, hash, operations}]` the packs its library calls
/// (reference 8.10), each at the hash this version carries, which an
/// approval pins, with the operations it may call; `texts` the
/// files of `hash` an approval keeps, by path from the pack's directory;
/// `changes` `{since, added, removed, changed: [{path, before, after}]}`
/// against the hash approved last (`since`, `null` with none), each text
/// whole, as `texts` shows them (each a file of a pack, held to its
/// limit, `clax_pack::file_limit`); `tests` what this build knows of the hash's
/// tests (`tests_of`). `environment` is
/// what this Clax allows a run of any agent, which a start holds each
/// agent to (`invalid_settings` past it): `{tiers, max_steps,
/// max_run_credits, max_run_minutes}`, `tiers` those it has a model for.
pub async fn list(
    State(s): State<AppState>,
    d: DeniedToGrants,
    headers: HeaderMap,
    aid: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let id = aid_of(aid)?;
    approver(&s, &d, &headers, &id).await?;
    let v = s
        .store_call_async(move |st| async move { view(&st, &id).await })
        .await?;
    Ok(Json(v))
}

async fn view(st: &Store, id: &ArtifactId) -> clax_core::Result<Value> {
    let a = st.get_artifact(id)?.ok_or(CoreError::NotFound)?;
    let n = a.current_version;
    let carried = st.version_packs(id, n)?;
    let approvals = st.pack_approvals(id)?;
    let in_force = st.packs_in_force(id)?;
    let mut packs = Vec::new();
    let checked = if carried.is_empty() {
        None
    } else {
        Some(crate::packs::check_version(st, id, n).await?)
    };
    for p in &carried {
        let mut each = Vec::new();
        for a in approvals.iter().filter(|a| a.name == p.name) {
            let mut v = json!(a);
            v["state"] = json!(st.pack_state(id, &a.name, &a.hash)?);
            each.push(v);
        }
        // Filled in from the version's files (`details`).
        let mut v = json!({
            "name": p.name, "hash": p.hash, "clax_pack": p.clax_pack, "data": p.data,
            "state": st.pack_state(id, &p.name, &p.hash)?,
            "in_force": in_force.iter().find(|f| f.name == p.name).map(|f| f.hash.clone()),
            "approvals": each,
        });
        if let Some((report, files)) = &checked {
            details(st, &mut v, p, &approvals, report, files)?;
        }
        v["tests"] = tests_of(st, id, p)?;
        packs.push(v);
    }
    let mut out = json!({"version": n, "packs": packs});
    let env = crate::agent_runs::environment(&clax_bot::RunSettings::from_store(st)?);
    out["environment"] = json!({
        "tiers": env.tiers.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
        "max_steps": env.max_steps,
        "max_run_credits": env.max_run_credits,
        "max_run_minutes": env.max_run_minutes,
    });
    Ok(out)
}

/// What a pack's view shows of its files: `needs`, `operations`,
/// `thread_default`, `depends_on`, `texts` and `changes`.
fn details(
    st: &Store,
    v: &mut Value,
    p: &clax_core::packs::VersionPack,
    approvals: &[clax_store::pack_approvals::PackApproval],
    report: &clax_pack::Report,
    files: &std::collections::BTreeMap<String, Vec<u8>>,
) -> clax_core::Result<()> {
    let texts = crate::packs::kept_texts(&p.name, files);
    if let Some(pack) = report.valid.iter().find(|x| x.name == p.name) {
        v["needs"] = needs_of(&texts);
        v["operations"] = json!(operations(pack));
        v["thread_default"] = json!(thread_default(pack));
        v["depends_on"] = depends_on(pack, report);
    }
    let last = approvals
        .iter()
        .filter(|a| a.name == p.name && a.hash != p.hash)
        .max_by(|a, b| a.approved_at.cmp(&b.approved_at));
    let before = match last {
        Some(a) => st.pack_text(&a.hash)?.map(|t| t.files).unwrap_or_default(),
        None => Default::default(),
    };
    v["changes"] = changes(last.map(|a| a.hash.as_str()), &before, &texts);
    v["texts"] = json!(texts);
    Ok(())
}

/// The packs `pack`'s library calls, each at the hash `report` reads for
/// it (`null` when the version carries none valid: the pack is then not
/// valid either), with the operations `needs.packs` names.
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

/// What this build of Clax knows of `p`'s tests (`clax_store::pack_tests`):
/// `{build, status, passed, total, accepted, refused}`, `status` `passed`,
/// `failed`, `inconclusive` or `null` (not run on this build), `accepted`
/// `{by, accepted_at, via}` when its undecided tests were accepted for this
/// clax, else `null`, and `refused` the code an approval of the hash is
/// refused with on this build (`tests_failed`, or `tests_inconclusive`
/// until its tests pass), `null` when it may be approved.
fn tests_of(
    st: &Store,
    id: &ArtifactId,
    p: &clax_core::packs::VersionPack,
) -> clax_core::Result<Value> {
    let build = crate::pack_tests::daemon_build();
    let result = st.pack_test_result(&p.hash, &p.clax_pack, &build)?;
    let accepted = st
        .pack_tests_acceptance(id, &p.hash, &build)?
        .map(|(by, at, via)| json!({"by": by, "accepted_at": at, "via": via}));
    Ok(json!({
        "build": build,
        "status": result.as_ref().map(|r| r.status),
        "passed": result.as_ref().map(|r| r.report["passed"].clone()),
        "total": result.as_ref().map(|r| r.report["total"].clone()),
        "accepted": accepted,
        "refused": match result.as_ref().map(|r| r.status) {
            Some(clax_store::pack_tests::TestStatus::Passed) => None,
            Some(clax_store::pack_tests::TestStatus::Failed) => {
                Some(clax_core::packs::CODE_TESTS_FAILED)
            }
            _ => Some(clax_core::packs::CODE_TESTS_INCONCLUSIVE),
        },
    }))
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

fn changes(
    since: Option<&str>,
    before: &std::collections::BTreeMap<String, String>,
    after: &std::collections::BTreeMap<String, String>,
) -> Value {
    let added: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let removed: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    let changed: Vec<Value> = after
        .iter()
        .filter_map(|(path, now)| {
            let was = before.get(path)?;
            (was != now).then(|| json!({"path": path, "before": was, "after": now}))
        })
        .collect();
    json!({"since": since, "added": added, "removed": removed, "changed": changed})
}

/// What an approval names: the version and hash it was shown, and the
/// operations it brings to thread runs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApproveBody {
    version: Option<u32>,
    hash: Option<String>,
    thread_ops: Option<Vec<String>>,
}

/// `PUT /api/artifacts/<id>/pack-approvals/<name>` `{version, hash,
/// thread_ops?}`: approves pack `name` at `hash`, which the current
/// version (`version`) must carry; `{approval, state}`. `thread_ops` names
/// the operations (`<name>.<op>`, each one the pack's library answers) it
/// brings to ClaxBot's thread runs; without it, `thread_default`. 400
/// `invalid_args` for a field missing or an operation the library does not
/// answer; 409 `stale_version` with `current` when the version is not
/// current or does not carry `name` at `hash`; 403 `draft` for a draft;
/// 400 `tests_failed` for a hash whose tests failed on this build, and 409
/// `tests_inconclusive` for one whose tests have not passed here yet (none
/// run on this build, or undecided, a hash published with its undecided
/// tests accepted included), whose tests are then run in the background so
/// the same approval may pass once they do: only a hash that passed its
/// tests on this build comes into force.
pub async fn approve(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    headers: HeaderMap,
    audit: AuditCtx,
    p: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<ApproveBody>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (aid, name) = p.map(|Path(p)| p).map_err(|_| ApiError::not_found())?;
    let id = parse_id(&aid)?;
    let caller = approver(&s, &d, &headers, &id).await?;
    let Json(b) = body.map_err(|e| ApiError::bad_request("invalid_args", e.body_text()))?;
    let (Some(version), Some(hash)) = (b.version, b.hash) else {
        return Err(ApiError::bad_request(
            "invalid_args",
            "version and hash are required: send the pack's version and hash you were shown",
        ));
    };
    let by = by(&caller);
    let events = s.events.clone();
    let v = s
        .store_call_async(move |st| async move {
            let approved = async {
                let st = &*st;
                let current = st
                    .get_artifact(&id)?
                    .ok_or(CoreError::NotFound)?
                    .current_version;
                let carried = st.version_packs(&id, current)?;
                if version != current || !carried.iter().any(|p| p.name == name && p.hash == hash) {
                    return Err(stale(current));
                }
                let approval =
                    new_approval(st, &id, current, &name, &hash, b.thread_ops, by).await?;
                let made = st
                    .approve_pack(&audit, &id, &approval)
                    .map_err(|e| match e {
                        CoreError::StaleVersion { current } => stale(current),
                        e => ApiError::from(e),
                    })?;
                events.publish(Event::Permissions {
                    artifact_id: id.as_str().to_string(),
                });
                let state = st.pack_state(&id, &name, &hash)?;
                Ok::<_, ApiError>(json!({"approval": made, "state": state}))
            };
            Ok(approved.await)
        })
        .await??;
    Ok(Json(v))
}

/// The 409 `stale_version` of an approval whose version or hash is not the
/// current one (`current`, the current version): as an approval of
/// capabilities is refused ([`CoreError::StaleVersion`]), in a pack's words.
fn stale(current: u32) -> ApiError {
    let mut e = ApiError::new(
        axum::http::StatusCode::CONFLICT,
        "stale_version",
        format!(
            "the pack to approve changed: the current version is {current}; read the packs \
             again and approve what they show"
        ),
    );
    e.extra.insert("current".into(), json!(current));
    e
}

/// The approval of `name` at `hash`, which version `n` of `id` carries, as
/// its files say: checked again, its hash taken again, `thread_ops`
/// checked against the library's operations.
async fn new_approval(
    st: &Store,
    id: &ArtifactId,
    n: u32,
    name: &str,
    hash: &str,
    thread_ops: Option<Vec<String>>,
    by: String,
) -> Result<clax_store::pack_approvals::NewApproval, ApiError> {
    use clax_store::pack_approvals::{Dep, NewApproval};
    let (report, files) = crate::packs::check_version(st, id, n).await?;
    let changed = || stale(n);
    let pack = report
        .valid
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(changed)?;
    if pack.hash.to_string() != hash {
        return Err(changed());
    }
    approvable(st, id, n, name, hash)?;
    let library: Vec<String> = pack
        .answerers
        .library
        .iter()
        .map(|op| format!("{name}.{op}"))
        .collect();
    let thread_ops = match thread_ops {
        None => thread_default(pack),
        Some(ops) => {
            if let Some(bad) = ops.iter().find(|o| !library.contains(o)) {
                return Err(ApiError::bad_request(
                    "invalid_args",
                    format!("{bad} is not an operation the pack's library answers"),
                ));
            }
            let mut ops = ops;
            ops.sort();
            ops.dedup();
            ops
        }
    };
    let deps = pack
        .manifest
        .packs
        .keys()
        .filter_map(|dep| {
            report.valid.iter().find(|p| p.name == *dep).map(|p| Dep {
                name: dep.clone(),
                hash: p.hash.to_string(),
            })
        })
        .collect();
    let texts = crate::packs::kept_texts(name, &files);
    Ok(NewApproval {
        name: name.to_string(),
        hash: hash.to_string(),
        version: n,
        needs: needs_of(&texts),
        deps,
        thread_ops,
        by,
        texts,
    })
}

/// That `name` at `hash`, which version `n` of `id` carries, may be
/// approved on this build: only once its tests passed here
/// (`clax_store::Store::pack_bindable`). Not yet passed (no result here,
/// or undecided, accepted or not), its tests are started in the
/// background.
///
/// # Errors
/// 400 `tests_failed` for a hash whose tests failed on this build; 409
/// `tests_inconclusive` for one whose tests have not passed here yet, which
/// the same approval may pass once they do; the store's.
fn approvable(st: &Store, id: &ArtifactId, n: u32, name: &str, hash: &str) -> Result<(), ApiError> {
    use clax_core::packs::Bindable;
    let Some(p) = st
        .version_packs(id, n)?
        .into_iter()
        .find(|p| p.name == name && p.hash == hash)
    else {
        return Err(stale(n));
    };
    match st.pack_bindable(id, n, &p)? {
        Bindable::Binds => Ok(()),
        Bindable::Failed => Err(ApiError::bad_request(
            clax_core::packs::CODE_TESTS_FAILED,
            format!(
                "the pack `{name}` at {hash} failed its tests on this build of Clax, so it \
                 cannot be approved; publish a version whose tests pass"
            ),
        )),
        Bindable::Undecided => Err(ApiError::new(
            axum::http::StatusCode::CONFLICT,
            clax_core::packs::CODE_TESTS_INCONCLUSIVE,
            format!(
                "the tests of the pack `{name}` at {hash} have not passed on this build of \
                 Clax, so it cannot be approved yet (a pack published with its undecided \
                 tests accepted is approved only once they pass); they are being run now: \
                 approve it again once they pass"
            ),
        )),
    }
}

/// `DELETE /api/artifacts/<id>/pack-approvals/<name>`: withdraws every
/// hash of pack `name`; `{withdrawn: [hash]}`, empty when none was
/// approved. A run pinned to a withdrawn hash is refused its next call.
/// 403 `draft` for a draft.
pub async fn withdraw(
    State(s): State<AppState>,
    d: DeniedToGrants,
    _o: SameOrigin,
    headers: HeaderMap,
    audit: AuditCtx,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    d.refuse_agents()?;
    let (aid, name) = p.map(|Path(p)| p).map_err(|_| ApiError::not_found())?;
    let id = parse_id(&aid)?;
    let caller = approver(&s, &d, &headers, &id).await?;
    let by = by(&caller);
    let events = s.events.clone();
    let v = s
        .store_call(move |st| {
            let withdrawn = st.withdraw_pack(&audit, &id, &name, &by)?;
            if !withdrawn.is_empty() {
                events.publish(Event::Permissions {
                    artifact_id: id.as_str().to_string(),
                });
            }
            Ok(json!({ "withdrawn": withdrawn }))
        })
        .await?;
    Ok(Json(v))
}
