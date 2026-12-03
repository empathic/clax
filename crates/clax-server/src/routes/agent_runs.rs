//! Runs of a clax's own agents (the packs design, step 7; the Pack API
//! reference, 5, 6.5, 6.6 and 11.2): a run of an agent file of a pack in
//! force, or of a variant of one, started on its clax through the API.
//!
//! - `POST /api/artifacts/<id>/agent-runs` with `{agent, request,
//!   version?, allow?, kept?}` starts one and answers 201 `{run}` (the run
//!   as `GET /api/bot/runs/<id>` shows it, with `agent`, and `words_by`:
//!   who last wrote the base agent's words, `{version, kind: "person" |
//!   "agent" | "claxbot", run?}`, as `GET /api/artifacts/<id>/packs` says
//!   it, or `null` when not known).
//! - `GET /api/artifacts/<id>/agent-runs/<run>` answers `{run}`, with the
//!   kind's `result` once it finished.
//! - `POST /api/artifacts/<id>/agent-runs/<run>/cancel` stops it.
//!
//! **Who may.** Whoever reads the clax and meets the agent's start level
//! (its agent file's `start`, or its variant's; `owner` when left out):
//! `crate::bot::may_start`, the one rule a start through the API, an
//! agent's MCP tool and the page's `bot` capability is held to. Whoever
//! answers for the clax (its owner; on a hosted Clax its maker) and their
//! agents meet every level; anyone else (a connected person, a hosted
//! member, their agents) meets it when the level the run writes the
//! clax's documents at is that level or above. Sending the clax's threads
//! to ClaxBot has nothing to do with it. The run acts for its starter's
//! person, under the clax's db rules as that person, and is paid for as a
//! thread run they sent is (`bot::admit_run`: their credits, their key or
//! the instance's).
//! A run starts at zero: it holds the pack's operations that the agent
//! (and a variant) allow, of the current version's hash, narrowed by the
//! starter's `allow`; no `clax` binding, so no
//! `draft.*`, `files.*`, `db.*` or `threads.*` of Clax's own. The
//! operations the open page answers are among them: an open page of the
//! clax's, viewed by the run's person, answers them
//! (`clax_bot::page_calls`), and with none open they are `unavailable`
//! (a call that waits parks the run until one opens).
//!
//! A clax's page starts runs through its own site ([`super::bot_pages`]),
//! by [`start_run`], the one start both share.
//!
//! **A variant** is a shared document (reference 6.1): a person or a
//! person's agent names the version they chose (`version`), and a start
//! against another is 409 `stale_version` with `current`. Who answers for
//! the clax and their agents may leave it out, and are given the current
//! one: on a person's own Clax the owner and the owner's agents; on a
//! hosted one whoever administers the clax (`clax_http::agent::administers`:
//! its maker, who stands there where the owner stands on their own Clax).
//!
//! **Refusals**, in order: 404 (no such clax, or one the caller does not
//! read); 403 `not_permitted` (no person to act for); 400 `invalid_request` (the body, an
//! `allow` pattern, a request not of the kind's type); 400
//! `version_required`; the resolver's 400 `unknown_agent`,
//! `agent_stale`, `agent_widens`, `invalid_settings`, `tests_failed` and
//! 409 `stale_version`, `tests_inconclusive` (the pack's tests have not
//! passed on this build yet: with no result kept, they are being run and
//! the same start may pass once they pass; kept inconclusive, the pack must
//! be fixed and published again); 403 `not_permitted` below the agent's
//! start level; 400 `agent_stale` for a pattern of the starter's
//! `allow` that matches no operation the agent holds; 400
//! `invalid_name`/403 `forbidden` for `kept`; the
//! refusals of a start (403 `no_flag`, `credits_exhausted`,
//! `not_configured`, `model_not_priced`); 409 `pack_changed` when a
//! publish changed the pack's hash between resolving the agent and making
//! the run; 429 `too_many_runs`.

use super::artifacts::path;
use crate::agent_runs::bindings_of;
use crate::agent_runs::{ResolvedAgent, StartRefusal, resolve_agent};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::Agent;
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::Store;
use clax_store::bot_runs::{NewAgentRun, Run, StepKind, VariantText};
use clax_surface::Pattern;
use serde::Deserialize;
use serde_json::{Value, json};

/// A start's refusal when the current version's hash of the agent's pack
/// is no longer the one it resolved (409, as an eval's start says it):
/// checked in the transaction that makes the run
/// (`Store::create_agent_run`).
pub const PACK_CHANGED: &str = clax_store::bot_runs::CODE_PACK_CHANGED;

/// The body of a start.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartBody {
    /// `<pack>/<agent>`, or `clax:agents/<name>` for a variant.
    pub(crate) agent: String,
    /// A value of the agent's kind's request type.
    pub(crate) request: Value,
    /// The variant's version the starter chose.
    #[serde(default)]
    pub(crate) version: Option<u64>,
    /// Allow patterns that narrow the run's operations; none narrows
    /// nothing, `[]` leaves none.
    #[serde(default)]
    pub(crate) allow: Option<Vec<String>>,
    /// The clax's long-lived state to start the run on, by name.
    #[serde(default)]
    pub(crate) kept: Option<String>,
}

/// A start made by a page of the clax ([`super::bot_pages`]): the page's
/// registration with the pages' hub, which must be its owner's (the
/// clax's, and the person viewing it) and of the agent's pack. The run's
/// events and end are told to it.
pub(crate) struct PageStart {
    pub(crate) registration: String,
    pub(crate) owner: clax_bot::bot_surfaces::OwnerKey,
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request("invalid_request", message.into())
}

/// The API error of a refused start.
fn refused(r: StartRefusal) -> ApiError {
    match r {
        // Tests not yet passed on this build: a conflict, as an undecided
        // publish is, that a run of the tests or a new version resolves.
        StartRefusal::Refused(r)
            if r.code == clax_pack::pack_agents::StartCode::TestsInconclusive =>
        {
            ApiError::new(StatusCode::CONFLICT, r.code.as_str(), r.message)
        }
        StartRefusal::Refused(r) => ApiError::bad_request(r.code.as_str(), r.message),
        StartRefusal::Stale { path, current } => {
            let mut e = ApiError::new(
                StatusCode::CONFLICT,
                crate::agent_runs::CODE_STALE_VERSION,
                format!("{path} is at version {current}: read it again and choose"),
            );
            e.extra.insert("current".into(), json!(current));
            e
        }
        StartRefusal::Store(e) => e.into(),
    }
}

/// The operations of `resolved` that `allow` (the starter's) also
/// matches; all of them when it is `None`.
///
/// # Errors
/// 400 `agent_stale` when a pattern of `allow` matches no operation the
/// agent (or its variant) holds, as a variant's pattern that matches
/// nothing its base allows is refused (Pack API reference 6.5): the
/// starter asked for something the run would not have.
fn narrowed(resolved: &ResolvedAgent, allow: Option<&[Pattern]>) -> Result<Vec<String>, ApiError> {
    if let Some(ps) = allow {
        let stale: Vec<String> = ps
            .iter()
            .filter(|p| !resolved.ops.iter().any(|op| p.matches(op)))
            .map(|p| format!("`{p}`"))
            .collect();
        if !stale.is_empty() {
            let holds: Vec<String> = resolved.ops.iter().map(|o| format!("`{o}`")).collect();
            return Err(ApiError::bad_request(
                clax_pack::pack_agents::StartCode::AgentStale.as_str(),
                format!(
                    "allow: {} {} no operation `{}` holds; it holds {}",
                    stale.join(", "),
                    if stale.len() == 1 { "matches" } else { "match" },
                    clax_surface::json::quoted(&agent_label(resolved)),
                    if holds.is_empty() {
                        "none".to_string()
                    } else {
                        holds.join(", ")
                    }
                ),
            ));
        }
    }
    Ok(resolved
        .ops
        .iter()
        .filter(|op| allow.is_none_or(|ps| ps.iter().any(|p| p.matches(op))))
        .cloned()
        .collect())
}

/// The name a start's refusal gives the agent `resolved` is of: the
/// variant's path for a variant, else `<pack>/<agent>`.
fn agent_label(resolved: &ResolvedAgent) -> String {
    resolved
        .variant
        .as_ref()
        .map_or_else(|| resolved.name(), |v| v.path.clone())
}

/// `POST /api/artifacts/<id>/agent-runs` (see the module docs).
pub async fn start(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::AgentRunsStart>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<String>, PathRejection>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    let aid = path(p)?;
    let id = ArtifactId::parse(&aid).map_err(|_| ApiError::not_found())?;
    let b: StartBody = serde_json::from_slice(&raw).map_err(|e| invalid(e.to_string()))?;
    let view = start_run(&s, &a.caller, audit, id, b, None).await?;
    Ok((StatusCode::CREATED, Json(json!({"run": view}))).into_response())
}

/// Starts a run of `b.agent` on the clax `id` for `caller` (the module
/// docs: who may, what it holds, who pays, the refusals in order), from
/// the page `page` names when a page starts it. Answers the run as these
/// routes show it.
///
/// # Errors
/// The module docs' refusals; for a page's start, 404
/// `unknown_registration` for a registration that is not the page's own
/// of the agent's pack.
pub(crate) async fn start_run(
    s: &AppState,
    caller: &Caller,
    audit: DeferredAudit,
    id: ArtifactId,
    b: StartBody,
    page: Option<PageStart>,
) -> Result<Value, ApiError> {
    let caller = caller.clone();
    let sender = super::bot::sender_of(&caller).ok_or_else(|| {
        ApiError::forbidden(
            "not_permitted",
            "only the owner, a connected person and their agents start a clax's agents",
        )
    })?;
    clax_http::seats::require_seat(s, &caller, &id).await?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    // Held to the bounds every allow list is (`allow_patterns`: so many
    // patterns, each no longer than an operation's name can be), as the
    // pages' hub, which a Worker keeps too, holds them.
    let definition_limits = s.bot_pages.limits().definition;
    let allow = b
        .allow
        .as_deref()
        .map(|list| clax_bot::bot_surfaces::allow_patterns(list, &definition_limits))
        .transpose()
        .map_err(invalid)?;
    // Who may start, and the document caller the variant is read as.
    let (who, id2, sender2) = (caller.clone(), id.clone(), sender.clone());
    let reads = s
        .store_call(move |st| {
            st.get_artifact(&id2)?.ok_or(CoreError::NotFound)?;
            let reads = match &who {
                Caller::OwnerAgent { .. } | Caller::PersonAgent { .. } => true,
                _ => super::bot::reads_artifact(st, hosted, &who, id2.as_str(), live)?,
            };
            if !reads {
                return Err(CoreError::NotFound);
            }
            // Who answers for the clax may leave a variant's version out.
            let answers = if hosted {
                clax_http::agent::administers(st, &who, id2.as_str(), true)?
            } else {
                matches!(who, Caller::Owner { .. } | Caller::OwnerAgent { .. })
            };
            let reads = crate::bot::reads_as(
                st,
                hosted,
                &sender2.person,
                sender2.agent_grant.as_deref(),
                id2.as_str(),
            )?;
            Ok((reads, answers))
        })
        .await?;
    let (reads, pins_optional) = reads;
    let variant = b.agent.starts_with(clax_pack::VARIANTS);
    if variant && b.version.is_none() && !pins_optional {
        return Err(ApiError::bad_request(
            "version_required",
            "a variant is a shared document: name the version you chose (`version`)",
        ));
    }
    let resolved = resolve_agent(s, &id, &b.agent, b.version, &reads)
        .await
        .map_err(refused)?;
    // Who may start it: the agent's own start level (`crate::bot::may_start`).
    let (id3, sender3, label, start) = (
        id.clone(),
        sender.clone(),
        agent_label(&resolved),
        resolved.start,
    );
    s.store_call(move |st| {
        crate::bot::may_start(
            st,
            hosted,
            &sender3.person,
            sender3.agent_grant.as_deref(),
            id3.as_str(),
            &label,
            start,
        )
    })
    .await?;
    let kind_name = resolved
        .kind
        .split_once('.')
        .map_or("", |(_, k)| k)
        .to_string();
    let kind = resolved
        .surface
        .kind(&kind_name)
        .ok_or_else(|| invalid(format!("the pack has no kind {kind_name}")))?;
    kind.check_request(&resolved.surface, &b.request)
        .map_err(|e| invalid(e.message))?;
    if let Some(page) = &page {
        s.bot_pages
            .find_for(&page.owner, &resolved.pack.name, &page.registration)
            .map_err(|e| clax_http::bot_surfaces::serve_refusal(&e))?;
    }
    let held = narrowed(&resolved, allow.as_deref())?;
    let bot = s.bot.clone();
    let max_live = s.bot_pages.limits().runs_per_registration;
    let view = s
        .store_call(move |st| {
            let ctx = audit.resolve(st)?;
            let art = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            if let Some(name) = b.kept.as_deref() {
                clax_store::app_data::kept::check_state_name(name).map_err(|e| match e {
                    CoreError::Invalid { message, .. } => {
                        CoreError::invalid("invalid_name", message)
                    }
                    other => other,
                })?;
            }
            let (key_source, model) = super::bot::admit_run(
                st,
                &bot,
                Some(&ctx),
                &sender.person,
                Some(id.as_str()),
                resolved.tier,
            )?;
            if b.kept.is_some() {
                crate::bot::kept_allowed(
                    st,
                    hosted,
                    &sender.person,
                    sender.agent_grant.as_deref(),
                    id.as_str(),
                )?;
            }
            let bindings = bindings_of(
                st,
                &id,
                &resolved,
                held,
                b.kept.as_deref(),
                page.as_ref().map(|p| p.registration.as_str()),
                None,
            )?;
            // Who last wrote the base agent's words, at the version that
            // carries the hash the run binds: information for the starter,
            // read before the run is made and `null` when it cannot be
            // read, so nothing after the run is made fails the start.
            let words = std::slice::from_ref(&resolved.words_paths);
            let words_by = crate::agent_runs::words_by(st, &id, resolved.pack.version, words)
                .ok()
                .and_then(|mut w| w.pop())
                .unwrap_or(Value::Null);
            let run = st.create_agent_run(
                &ctx,
                NewAgentRun {
                    artifact_id: id.as_str().to_string(),
                    base_version: art.current_version,
                    kind: resolved.kind.clone(),
                    request: b.request,
                    bindings,
                    person: sender.person.clone(),
                    model,
                    key_source,
                    agent_grant: sender.agent_grant.clone(),
                    parent_run: None,
                    variant: resolved.variant.as_ref().map(|v| VariantText {
                        sha256: v.sha256.clone(),
                        path: v.path.clone(),
                        version: v.version,
                        json: v.json.clone(),
                    }),
                },
                max_live,
            )?;
            let mut view = agent_run_view(st, &run)?;
            view["words_by"] = words_by;
            Ok(view)
        })
        .await
        .map_err(|mut e| {
            // A cap on live runs is a 429, as the hub's is.
            if e.code == clax_store::bot_runs::CODE_TOO_MANY_RUNS {
                e.status = StatusCode::TOO_MANY_REQUESTS;
            }
            // A pack changed under the start is a conflict, as an eval's.
            if e.code == PACK_CHANGED {
                e.status = StatusCode::CONFLICT;
            }
            e
        })?;
    if let Some(rid) = view["id"].as_str() {
        s.bot.runs.started(rid);
    }
    Ok(view)
}

/// The agent a run of a pack's agent is of (`<pack>/<agent>`, or the
/// variant's path), from its pack binding; `None` for any other run.
pub(crate) fn agent_of(st: &Store, run: &Run) -> clax_core::Result<Option<String>> {
    let Some((_, made)) = st.run_as_made(&run.id)? else {
        return Ok(None);
    };
    let Ok(bindings) = made.bindings() else {
        return Ok(None);
    };
    Ok(bindings.all().iter().find_map(|b| {
        let pin = clax_bot::library::PackPin::of(b.scope())?;
        let agent = clax_bot::library::AgentPin::of(b.scope())?;
        Some(match agent.variant {
            Some(v) => v.path,
            None => format!("{}/{}", pin.name, agent.name),
        })
    }))
}

/// A run of a pack's agent as these routes show it: the run's view, with
/// `agent`, its `kind` and, once it finished, the kind's `result`.
pub(crate) fn agent_run_view(st: &Store, run: &Run) -> clax_core::Result<Value> {
    let mut v = super::bot::run_view(st, run)?;
    v["agent"] = json!(agent_of(st, run)?);
    if let Some((_, made)) = st.run_as_made(&run.id)? {
        v["kind"] = json!(made.kind);
        // What the run was made with, from its bindings: the packs bound,
        // each at its hash; those left out and why; the variant, its
        // version and its copy's hash; the tier; the long-lived state.
        let (mut packs, mut left_out) = (Vec::new(), Vec::new());
        let (mut variant, mut tier, mut kept) = (Value::Null, Value::Null, Value::Null);
        if let Ok(bindings) = made.bindings() {
            for b in bindings.all() {
                if let Some(pin) = clax_bot::library::PackPin::of(b.scope()) {
                    packs.push(json!({"name": pin.name, "hash": pin.hash}));
                }
                if let Some(agent) = clax_bot::library::AgentPin::of(b.scope()) {
                    tier = json!(agent.tier);
                    if let Some(var) = agent.variant {
                        variant =
                            json!({"path": var.path, "version": var.version, "sha256": var.sha256});
                    }
                }
                if let Some(out) = b.scope().get("packs_left_out").and_then(Value::as_array) {
                    left_out.extend(
                        out.iter()
                            .map(|o| json!({"name": o["name"], "why": o["why"]})),
                    );
                }
                if b.surface() == clax_store::bot_runs::KEPT_SURFACE {
                    kept = b.scope().get("name").cloned().unwrap_or(Value::Null);
                }
            }
        }
        v["packs"] = json!(packs);
        v["packs_left_out"] = json!(left_out);
        v["variant"] = variant;
        v["tier"] = tier;
        v["kept"] = kept;
    }
    if let Some((_, steps)) = st.run_with_steps(&run.id)? {
        let result = steps
            .iter()
            .rev()
            .find(|step| step.kind == StepKind::Finish)
            .and_then(|step| step.payload.as_ref())
            .and_then(|p| p.get("result").cloned());
        v["result"] = result.unwrap_or(Value::Null);
    }
    Ok(v)
}

/// `run` as `access` is shown it: whole to its person and an admin; to an
/// overseer (a hosted admin beyond its clax) what it cost, who it acts for
/// and when, never its artifact, steps, agent or result, which were made
/// under its person's db rules.
pub(crate) fn shown(
    st: &Store,
    run: &Run,
    access: super::bot::RunAccess,
) -> clax_core::Result<Value> {
    let mut v = agent_run_view(st, run)?;
    if access == super::bot::RunAccess::Overseer {
        super::bot::for_overseer(&mut v);
        for k in [
            "result",
            "agent",
            "kind",
            "packs",
            "packs_left_out",
            "variant",
            "tier",
            "kept",
        ] {
            v[k] = Value::Null;
        }
    }
    Ok(v)
}

/// Run `rid` of a pack's agent on `aid`, as `caller` may see it; 404 for
/// any other run and for one they may not see.
pub(crate) fn agent_run(
    st: &Store,
    hosted: bool,
    live: bool,
    caller: &Caller,
    aid: &ArtifactId,
    rid: &str,
) -> clax_core::Result<(Run, super::bot::RunAccess)> {
    let run = st.run(rid)?.ok_or(CoreError::NotFound)?;
    if run.artifact_id != aid.as_str() || agent_of(st, &run)?.is_none() {
        return Err(CoreError::NotFound);
    }
    let access = match caller {
        // An agent sees the runs of its own person.
        Caller::OwnerAgent { .. } | Caller::PersonAgent { .. } => {
            if super::bot::acting_for(caller).as_deref() == Some(run.person.as_str()) {
                super::bot::RunAccess::Acting
            } else {
                return Err(CoreError::NotFound);
            }
        }
        _ => super::bot::run_access(st, hosted, live, caller, &run)?,
    };
    Ok((run, access))
}

/// `GET /api/artifacts/<id>/agent-runs/<run>`.
pub async fn get(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::AgentRunsGet>,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, rid) = path(p)?;
    let id = ArtifactId::parse(&aid).map_err(|_| ApiError::not_found())?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let caller = a.caller.clone();
    let v = s
        .store_call(move |st| {
            let (run, access) = agent_run(st, hosted, live, &caller, &id, &rid)?;
            shown(st, &run, access)
        })
        .await?;
    Ok(Json(json!({"run": v})))
}

/// `POST /api/artifacts/<id>/agent-runs/<run>/cancel`: by the person it
/// acts for, their agents, or an admin.
pub async fn cancel(
    State(s): State<AppState>,
    a: Agent<clax_http::agent::AgentRunsCancel>,
    _o: SameOrigin,
    audit: DeferredAudit,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, rid) = path(p)?;
    let id = ArtifactId::parse(&aid).map_err(|_| ApiError::not_found())?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let caller = a.caller.clone();
    let v = s
        .store_call(move |st| {
            let (run, access) = agent_run(st, hosted, live, &caller, &id, &rid)?;
            if !access.controls() {
                return Err(CoreError::invalid(
                    "not_permitted",
                    "only the person this run acts for, or an admin, stops it",
                ));
            }
            let ctx = audit.resolve(st)?;
            let run = st.cancel_run(&ctx, &run.id)?;
            shown(st, &run, access)
        })
        .await?;
    if let Some(rid) = v["id"].as_str() {
        s.bot.runs.cancelled(rid);
    }
    Ok(Json(json!({"run": v})))
}
