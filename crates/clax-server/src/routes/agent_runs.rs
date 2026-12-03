//! Runs of a clax's own agents (the packs design, step 7; the Pack API
//! reference, 5, 6.5, 6.6 and 11.2): a run of an agent file of a pack in
//! force, or of a variant of one, started on its clax through the API.
//!
//! - `POST /api/artifacts/<id>/agent-runs` with `{agent, request,
//!   version?, allow?, kept?}` starts one and answers 201 `{run}` (the run
//!   as `GET /api/bot/runs/<id>` shows it, with `agent`).
//! - `GET /api/artifacts/<id>/agent-runs/<run>` answers `{run}`, with the
//!   kind's `result` once it finished.
//! - `POST /api/artifacts/<id>/agent-runs/<run>/cancel` stops it.
//!
//! **Who may.** Whoever may send the clax's threads to ClaxBot
//! (`people::may_send_at`, the `comments`/`send` right, no new one): the
//! owner, a connected person, and their agents (an agent by the same
//! right on its grant). The run acts for its starter's person, under the
//! clax's db rules as that person, and is paid for as a thread run they
//! sent is (`bot::admit_run`: their credits, their key or the instance's).
//! A run starts at zero: it holds the pack's operations that the agent
//! (and a variant) allow, of the hash in force (whose approval names them
//! all), narrowed by the starter's `allow`; no `clax` binding, so no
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
//! against another is 409 `stale_version` with `current`. The owner and
//! the owner's agents may leave it out, and are given the current one.
//!
//! **Refusals**, in order: 404 (no such clax, or one the caller does not
//! read); 403 `not_permitted`; 400 `invalid_request` (the body, an
//! `allow` pattern, a request not of the kind's type); 400
//! `version_required`; the resolver's 400 `unknown_agent`,
//! `agent_stale`, `agent_widens`, `invalid_settings` and 409
//! `stale_version`; 400 `agent_stale` for a pattern of the starter's
//! `allow` that matches no operation the agent holds; 400
//! `invalid_name`/403 `forbidden` for `kept`; the
//! refusals of a start (403 `no_flag`, `credits_exhausted`,
//! `not_configured`, `model_not_priced`); 429 `too_many_runs`.

use super::artifacts::path;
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
use clax_store::bot_runs::{Bindings, NewAgentRun, Run, StepKind, StoredBinding, VariantText};
use clax_surface::Pattern;
use serde::Deserialize;
use serde_json::{Value, json};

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
                clax_pack::approved::StartCode::AgentStale.as_str(),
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

/// The run's bindings: its pack's, pinned to the hash in force with its
/// agent ([`clax_bot::library::agent_binding`]) and the operations it
/// holds (`held`: its library's, and those the open page answers), naming
/// the page that started it when one did
/// ([`clax_bot::library::page_scope`]); the skills it is told of for
/// them, when there are any; its long-lived state, when it is started on
/// one. Never Clax's own surface: no run of a clax's agent edits the clax.
///
/// For an eval's trial (`fixture`), the pack's binding names the trial
/// ([`clax_bot::library::fixture_binding`]): its documents are the
/// trial's scratch store, and the operations the open page answers are
/// the case's script's to answer.
pub(crate) fn bindings_of(
    st: &Store,
    aid: &ArtifactId,
    resolved: &ResolvedAgent,
    held: Vec<String>,
    kept: Option<&str>,
    page: Option<&str>,
    fixture: Option<&clax_bot::library::Fixture>,
) -> clax_core::Result<Bindings> {
    let p = &resolved.pack;
    let pin = clax_bot::library::PackPin {
        artifact: aid.as_str().to_string(),
        name: p.name.clone(),
        hash: p.hash.clone(),
        version: p.version,
        data: p.data,
    };
    let agent = clax_bot::library::AgentPin {
        name: resolved.agent.clone(),
        sha256: resolved.agent_sha256.clone(),
        declares: resolved.base_ops.clone(),
        limits: clax_bot::surface::SurfaceLimits {
            max_effects: None,
            max_steps: resolved.limits.max_steps,
            max_run_minutes: resolved.limits.max_run_minutes,
            max_run_credits: resolved.limits.max_run_credits.map(u64::from),
        },
        tier: Some(resolved.tier.as_str().to_string()),
        variant: resolved
            .variant
            .as_ref()
            .map(|v| clax_bot::library::VariantPin {
                path: v.path.clone(),
                version: v.version,
                sha256: v.sha256.clone(),
            }),
    };
    // The pack with the packs its library calls (reference 8.10), as
    // their approvals kept them: a pack that depends on another reads only
    // with it.
    let tree = clax_bot::library::read_tree(st, &pin).map_err(|why| {
        CoreError::invalid(
            "internal",
            format!("the pack {} does not read: {why}", p.name),
        )
    })?;
    let pack = tree.pack(&p.name).cloned().ok_or(CoreError::NotFound)?;
    // Every operation of the pack's surface is answered: by its library,
    // or by an open page (`clax_bot::page_calls`).
    let held: Vec<String> = held
        .into_iter()
        .filter(|op| pack.surface.operation(op).is_some())
        .collect();
    let mut binding = match fixture {
        Some(f) => clax_bot::library::fixture_binding(&pin, &agent, f, held.clone()),
        None => clax_bot::library::agent_binding(&pin, &agent, held.clone()),
    };
    if let Some(registration) = page {
        let mut scope = binding.scope().clone();
        clax_bot::library::page_scope(&mut scope, registration);
        binding = StoredBinding::bound(
            binding.surface().to_string(),
            binding.hash().map(str::to_string),
            None,
            None,
            scope,
            held.clone(),
        );
    }
    let mut all = vec![binding];
    let told = clax_bot::skills::skills_told(&pack, &p.hash, &held);
    all.extend(clax_bot::skills::skills_binding(told));
    if let Some(name) = kept {
        all.push(StoredBinding::kept(aid.as_str(), name));
    }
    Bindings::bound(all).map_err(|e| CoreError::invalid("run_invalid", format!("{e:?}")))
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
    // patterns, each no longer than an operation's name can be).
    let definition_limits = s.bot_surfaces.limits().definition;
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
            if !super::people::may_send_at(st, &who, &id2)? {
                return Err(CoreError::invalid(
                    "not_permitted",
                    "you may not start this clax's agents",
                ));
            }
            crate::bot::reads_as(
                st,
                hosted,
                &sender2.person,
                sender2.agent_grant.as_deref(),
                id2.as_str(),
            )
        })
        .await?;
    let variant = b.agent.starts_with(clax_pack::VARIANTS);
    let pins_optional = matches!(caller, Caller::Owner { .. } | Caller::OwnerAgent { .. });
    if variant && b.version.is_none() && !pins_optional {
        return Err(ApiError::bad_request(
            "version_required",
            "a variant is a shared document: name the version you chose (`version`)",
        ));
    }
    let resolved = resolve_agent(s, &id, &b.agent, b.version, &reads)
        .await
        .map_err(refused)?;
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
    let max_live = s.bot_surfaces.limits().runs_per_registration;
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
                &ctx,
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
            agent_run_view(st, &run)
        })
        .await
        .map_err(|mut e| {
            // A cap on live runs is a 429, as the hub's is.
            if e.code == clax_store::bot_runs::CODE_TOO_MANY_RUNS {
                e.status = StatusCode::TOO_MANY_REQUESTS;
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
fn agent_of(st: &Store, run: &Run) -> clax_core::Result<Option<String>> {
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
