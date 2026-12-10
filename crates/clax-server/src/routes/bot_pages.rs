//! The `bot` capability's routes: a clax's page answers its packs' page
//! operations and starts the clax's agents (the packs design, section 3,
//! "The open-page provider"; `docs/contract.md`, "The `bot` capability").
//!
//! They are the site API's alone (`super::site_api`): mounted in its own
//! router and in no other, so they exist only at
//! `<site>/_clax/api/bot/…`, for a caller the site admitted, with the page
//! marker it sets. The artifact is always the site's, never a parameter,
//! and the viewer is the site's caller, never a field of the body.
//!
//! | `/_clax/api/…` | Body | Answer |
//! |---|---|---|
//! | `POST bot/pages` | `{pack, registration?, operations: [dotted]}` | `{registration, operations, pack, pack_hash}` |
//! | `POST bot/pages/<registration>/serve` | `{wait_ms, answers?}` | the host protocol's `ServeResponse` |
//! | `POST bot/runs` | `{agent, request, registration, allow?}` | 201 `{run}` |
//! | `GET bot/runs/<run>` | none | `{run}`, with the kind's `result` once it finished |
//! | `POST bot/runs/<run>/cancel` | none | `{run}` |
//!
//! **Who may.** Whoever answers for the clax (`crate::bot::pages::answers_for`):
//! on a person's own Clax its owner; on a hosted one the page's maker, who
//! stands there where the owner stands on their own Clax (the instance's
//! admin only at a page they made). That while the clax declares `bot` and
//! its approval is in force: 403 `owner_only` for any other caller (another
//! person, the admin at another's page, a guest, a link viewer, a visitor),
//! `not_declared` and `not_approved` as `sample`'s. A Clax whose runs bind
//! no pack (`Bot::packs` false: no driver serves them): 501 `not_yet`.
//! Every request is checked again, so a withdrawn approval refuses the
//! next.
//!
//! **Where.** A daemon and a Worker alike: the pages' hub
//! (`AppState::bot_pages`) is in memory, so a daemon's restart and a
//! Durable Object's eviction both forget every registration. The page's
//! bridge meets that as `unknown_registration` and registers again, and
//! its registration takes over the calls its earlier one held
//! (`Store::take_over_page_calls`).
//!
//! **Registering.** A page registers once for each pack whose page
//! operations it answers, or whose agents it starts: `pack` is a pack in
//! force on the clax (404 `unknown_pack` otherwise;
//! 400 `tests_failed` for one whose tests failed on this build, 409
//! `tests_inconclusive`, to try again, for one whose tests have not passed
//! here yet, as a start of its agents is refused), and `operations`
//! (none for a page that only starts runs) name operations of that pack,
//! each one its manifest gives the page (`page`, or tagged `@waits`; 400
//! `not_page_operation` otherwise). A run is never offered to a page for
//! an operation it did not name. The registration is the pack's surface at the hash in
//! force, made for the owner key `(artifact, viewer)`
//! (`clax_bot::bot_surfaces::OwnerKey`) under the pages' limits
//! (`HubLimits::pages`); going on as one needs that owner. When it is
//! made, calls of the viewer's runs that a page of theirs no longer
//! connected had not taken are offered to it (`Store::reoffer_page_calls`),
//! and runs of theirs parked for want of a page are woken
//! (`Store::runs_waiting_for_page`); each `serve` offers them again.
//!
//! **Serving** is the host protocol's long-poll on the pages' hub
//! (`clax_http::bot_surfaces::serve_on`): a call's answer is judged by the
//! pack surface it was made under, once, before its deadline, as an
//! outside host's is. Another viewer's, another artifact's or a host's
//! registration is 404 `unknown_registration`.
//!
//! **Starting** is the one start agent runs have
//! (`super::agent_runs::start_run`): the run acts for the viewer, holds at
//! most what the agent (and a variant) and the pack's approval allow,
//! narrowed by `allow`, and never Clax's own surface, so it cannot edit
//! the clax. `registration` must be the page's own of the agent's pack:
//! the run's events and end are told to it. **Who pays** is the author's
//! declaration (`capabilities.bot.pays`): the viewer (the default), who
//! was told so when they approved `bot`, or the author, which no meter
//! bounds yet: 403 `author_pays_unavailable`, nothing started.
//!
//! **Reading and cancelling** reach only a run the viewer started from a
//! page of this clax: any other is 404 `unknown_run`.

use super::agent_runs::{PageStart, StartBody, agent_run, shown, start_run};
use super::artifacts::path;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use clax_bot::bot_surfaces::OwnerKey;
use clax_core::{ArtifactId, CoreError};
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::bot_surfaces::{
    PageTag, Registrant, Which, fresh_id, register_refusal, serve_on, serve_refusal,
};
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_surface::wire::{self, Notation, RegisterRequest, ServeRequest};
use serde::Deserialize;
use serde_json::{Value, json};

/// The code of a start a clax whose author pays for its page's runs asks
/// for: no meter bounds what an author's budget spends on others yet.
pub const CODE_AUTHOR_PAYS_UNAVAILABLE: &str = "author_pays_unavailable";

/// The code of a page's start that names a long-lived state (`kept`):
/// approving `bot` names none, so a page starts its runs on none.
pub const CODE_KEPT_NOT_FOR_PAGES: &str = "kept_not_for_pages";

/// The body of `POST bot/pages`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterBody {
    /// The pack, by name.
    pack: String,
    /// A registration of this page's made before, to go on as it.
    #[serde(default)]
    registration: Option<String>,
    /// The operations the page gives handlers for, dotted.
    operations: Vec<String>,
}

/// The body of `POST bot/runs`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRunBody {
    agent: String,
    request: Value,
    /// The page's registration of the agent's pack.
    registration: String,
    #[serde(default)]
    allow: Option<Vec<String>>,
    #[serde(default)]
    kept: Option<String>,
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::bad_request("invalid_request", message.into())
}

/// 403 `pages_only` unless the request came through the site, which
/// marks it as a page's: the only way these routes are reached.
fn from_page(headers: &HeaderMap) -> Result<(), ApiError> {
    let page = headers
        .get(clax_http::headers::VIA_HEADER)
        .is_some_and(|v| v.as_bytes() == b"page");
    if page {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "pages_only",
            "these routes answer a clax's own page, through its site",
        ))
    }
}

/// The person the site's caller is, as a run of theirs acts for them
/// (`*owner` for the owner, a person's public ID), before it is asked
/// whether they answer for the clax; `None` for anyone else (a guest, a
/// link viewer, a visitor, an agent).
fn person_of(caller: &Caller) -> Option<String> {
    match caller {
        Caller::Owner { .. } => Some(clax_store::roles::OWNER.to_string()),
        Caller::Person { viewer } => Some(viewer.public_id.clone()),
        _ => None,
    }
}

/// 403 `owner_only`: the caller does not answer for the clax.
fn owner_only() -> ApiError {
    ApiError::forbidden(
        "owner_only",
        "ClaxBot agents serve only who answers for this clax: its owner on a person's own Clax, \
         its maker on a hosted one",
    )
}

/// The page's artifact and owner key, once it may use `bot` now (the
/// module docs, "Who may"), with the declaration in force.
async fn admitted(
    s: &AppState,
    headers: &HeaderMap,
    caller: &Caller,
    aid: &str,
) -> Result<(ArtifactId, OwnerKey, Value), ApiError> {
    from_page(headers)?;
    let id = ArtifactId::parse(aid).map_err(|_| ApiError::not_found())?;
    if !s.bot.packs {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_yet",
            "this Clax runs no clax's packs, so its pages start no agent and answer no run",
        ));
    }
    let person = person_of(caller).ok_or_else(owner_only)?;
    let (id2, hosted, viewer) = (id.clone(), s.hosted.is_some(), person.clone());
    let (artifact, in_force, answers) = s
        .store_call(move |st| {
            let Some(a) = st.get_artifact(&id2)? else {
                return Ok(None);
            };
            let answers = crate::bot::pages::answers_for(st, hosted, &viewer, id2.as_str())?;
            Ok(Some((a, st.capabilities_in_force(&id2)?, answers)))
        })
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !answers {
        return Err(owner_only());
    }
    let viewer = person;
    if artifact.capabilities.get("bot").is_none() {
        return Err(ApiError::forbidden(
            "not_declared",
            "this clax does not declare bot",
        ));
    }
    if in_force.get("bot").is_none() {
        return Err(ApiError::forbidden(
            "not_approved",
            "bot waits for approval in Clax",
        ));
    }
    let owner = OwnerKey {
        artifact_id: id.as_str().to_string(),
        viewer,
    };
    Ok((id, owner, in_force))
}

/// Offers `to` the calls the owner's other registrations of `tag`'s pack,
/// no longer connected, had not taken; with `wake` (a registration, never
/// a `serve`, so a run is woken once for each page that opens), takes over
/// the open calls of the owner's registrations no hub holds any more (the
/// daemon started again: [`clax_store::Store::take_over_page_calls`]) and
/// wakes the owner's runs parked for want of a page that answers the
/// operation they wait on.
async fn adopt(s: &AppState, owner: &OwnerKey, to: &str, tag: &PageTag, wake: bool) {
    let pages = s.bot_pages.clone();
    let definition = pages.registration(to, |r| r.hash.to_string());
    let Some(definition) = definition else {
        return;
    };
    let away: Vec<String> = pages
        .owned(owner, &tag.pack)
        .into_iter()
        .filter(|o| !o.connected && o.id != to && o.hash == definition)
        .map(|o| o.id)
        .collect();
    // On a registration, the open calls of registrations no hub holds any
    // more (the daemon started again since they were made) are taken over.
    let orphaned: Vec<String> = if wake {
        let (aid, person, def) = (
            owner.artifact_id.clone(),
            owner.viewer.clone(),
            definition.clone(),
        );
        let open = s
            .store_call(move |st| st.open_page_calls(&def, &aid, &person))
            .await
            .unwrap_or_default();
        open.into_iter()
            .filter(|(_, reg)| {
                reg != to && pages.registration(reg, |_| ()).is_none() && !held_by_hosts(s, reg)
            })
            .map(|(id, _)| id)
            .collect()
    } else {
        Vec::new()
    };
    let (owner2, to2, pack) = (owner.clone(), to.to_string(), tag.pack.clone());
    let answers = tag.operations.clone();
    let woken = s
        .store_call(move |st| {
            let now = st.now_utc();
            let mut moved = st.reoffer_page_calls(
                &to2,
                &away,
                &definition,
                &owner2.artifact_id,
                &owner2.viewer,
            )?;
            let (taken, settled) = st.take_over_page_calls(&to2, &orphaned, now)?;
            moved.extend(taken);
            let mut woken = settled;
            let waiting = if wake {
                st.runs_waiting_for_page(&owner2.artifact_id, &owner2.viewer, &pack)?
            } else {
                Vec::new()
            };
            for (run, op) in waiting {
                if answers.contains(&op) && st.unpark_run(&run, now)?.is_some() {
                    woken.push(run);
                }
            }
            Ok((moved, woken))
        })
        .await;
    match woken {
        Ok((moved, woken)) => {
            if !moved.is_empty() {
                s.bot_pages.broker().with(|hub, _, _| hub.notify(to));
            }
            for run in woken {
                s.bot.runs.started(&run);
            }
        }
        Err(e) => tracing::warn!(
            code = e.code,
            "a page's calls were not offered to its registration {to}: {}",
            e.message
        ),
    }
}

/// Whether the hosts' hub holds the registration `id`: a native daemon's
/// alone ([`AppState::bot_surfaces`]); a Worker keeps no hosts' hub.
#[cfg(not(target_arch = "wasm32"))]
fn held_by_hosts(s: &AppState, id: &str) -> bool {
    s.bot_surfaces.registration(id, |_| ()).is_some()
}

/// Whether the hosts' hub holds the registration `id`: a Worker keeps
/// none.
#[cfg(target_arch = "wasm32")]
fn held_by_hosts(_s: &AppState, _id: &str) -> bool {
    false
}

/// `POST bot/pages` (the module docs, "Registering").
pub async fn register(
    State(s): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    audit: DeferredAudit,
    p: Result<Path<String>, PathRejection>,
    raw: Bytes,
) -> Result<Json<Value>, ApiError> {
    let aid = path(p)?;
    let (id, owner, _) = admitted(&s, &headers, &caller, &aid).await?;
    let b: RegisterBody = serde_json::from_slice(&raw).map_err(|e| invalid(e.to_string()))?;
    let pack_name = b.pack;
    let mut operations: Vec<String> = Vec::new();
    for op in &b.operations {
        if op.split_once('.').map(|(p, _)| p) != Some(pack_name.as_str()) {
            return Err(invalid(format!(
                "`operations` name operations of the pack `{pack_name}`: register once for \
                 each pack"
            )));
        }
        if operations.contains(op) {
            return Err(invalid(format!("`operations` names {op} twice")));
        }
        operations.push(op.clone());
    }
    let (id2, name) = (id.clone(), pack_name.clone());
    let found = s
        .store_call(move |st| {
            let Some((bound, binds)) = crate::agent_runs::bindable_pack(st, &id2, &name)? else {
                return Ok(Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "unknown_pack",
                    crate::agent_runs::not_in_force(st, &id2, &name)?,
                )));
            };
            // As a start of one of its agents is refused: no new run binds
            // it.
            match binds {
                clax_core::packs::Bindable::Binds => {}
                clax_core::packs::Bindable::Failed => {
                    return Ok(Err(ApiError::new(
                        StatusCode::BAD_REQUEST,
                        clax_core::packs::CODE_TESTS_FAILED,
                        format!(
                            "the pack `{name}` at {} failed its tests on this build, so no \
                             new run binds it; publish a version whose tests pass",
                            bound.hash
                        ),
                    )));
                }
                clax_core::packs::Bindable::Undecided => {
                    return Ok(Err(ApiError::new(
                        StatusCode::CONFLICT,
                        clax_core::packs::CODE_TESTS_INCONCLUSIVE,
                        format!(
                            "the tests of the pack `{name}` at {} have not passed on this \
                             build of Clax, so no new run binds it; they are being run now: \
                             register again once they pass",
                            bound.hash
                        ),
                    )));
                }
            }
            let texts = st.pack_text(&bound.hash)?.ok_or(CoreError::NotFound)?;
            let pack = clax_bot::library::pack_of(&name, &texts.files).map_err(|why| {
                CoreError::invalid("internal", format!("the pack {name} does not read: {why}"))
            })?;
            Ok(Ok((bound.hash, pack)))
        })
        .await?;
    let (pack_hash, pack) = found?;
    let prefix = format!("{pack_name}.");
    for op in &operations {
        let below = op.strip_prefix(&prefix).unwrap_or(op);
        if !pack.answerers.page.contains(below) {
            return Err(ApiError::bad_request(
                "not_page_operation",
                format!(
                    "{op} is not an operation the pack gives the page: its manifest's `page` \
                     lists the page's, and every operation tagged @waits is the page's"
                ),
            ));
        }
    }
    let mut request = json!({
        "clax_surface": wire::VERSION,
        "notation": Notation::Manifest,
        "definition": clax_surface::canonical_manifest(&pack.surface),
    });
    if let Some(id) = b.registration {
        request["registration"] = json!(id);
    }
    let request: RegisterRequest =
        serde_json::from_value(request).map_err(|e| invalid(e.to_string()))?;
    let pages = s.bot_pages.clone();
    let (owner2, name) = (owner.clone(), pack_name.clone());
    let registered = s
        .store_call(move |st| {
            let registrant = Registrant {
                ctx: audit.resolve(st)?,
                person: owner2.viewer.clone(),
            };
            Ok(pages.register_for(registrant, &owner2, &name, &request, &fresh_id()))
        })
        .await?
        .map_err(|e| register_refusal(&e))?;
    let tag = PageTag {
        pack: pack_name.clone(),
        pack_hash: pack_hash.clone(),
        operations: operations.clone(),
    };
    s.bot_pages.tag_page(&registered.registration, tag.clone());
    adopt(&s, &owner, &registered.registration, &tag, true).await;
    Ok(Json(json!({
        "registration": registered.registration,
        "operations": operations,
        "pack": pack_name,
        "pack_hash": pack_hash,
    })))
}

/// `POST bot/pages/<registration>/serve` (the module docs, "Serving").
pub async fn serve(
    State(s): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    p: Result<Path<(String, String)>, PathRejection>,
    raw: Bytes,
) -> Result<Json<Value>, ApiError> {
    let (aid, registration) = path(p)?;
    let (_, owner, _) = admitted(&s, &headers, &caller, &aid).await?;
    let unknown = || serve_refusal(&clax_bot::bot_surfaces::ServeError::UnknownRegistration);
    let tag = s.bot_pages.page_tag(&registration).ok_or_else(unknown)?;
    s.bot_pages
        .find_for(&owner, &tag.pack, &registration)
        .map_err(|e| serve_refusal(&e))?;
    let mut body: Value = serde_json::from_slice(&raw).map_err(|e| invalid(e.to_string()))?;
    let Some(fields) = body.as_object_mut() else {
        return Err(invalid("a serve's body is an object"));
    };
    if fields.contains_key("registration") {
        return Err(invalid("the registration is the route's, not the body's"));
    }
    fields.insert("registration".into(), json!(registration));
    let request: ServeRequest = serde_json::from_value(body).map_err(|e| invalid(e.to_string()))?;
    adopt(&s, &owner, &registration, &tag, false).await;
    let answered = serve_on(&s, Which::Pages, tag.pack, request)
        .await
        .map_err(|e| serve_refusal(&e))?;
    Ok(Json(serde_json::to_value(answered).unwrap_or(Value::Null)))
}

/// `POST bot/runs` (the module docs, "Starting").
pub async fn start(
    State(s): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    audit: DeferredAudit,
    p: Result<Path<String>, PathRejection>,
    raw: Bytes,
) -> Result<Response, ApiError> {
    let aid = path(p)?;
    let (id, owner, in_force) = admitted(&s, &headers, &caller, &aid).await?;
    let b: StartRunBody = serde_json::from_slice(&raw).map_err(|e| invalid(e.to_string()))?;
    // A page names no long-lived state: approving `bot` named none.
    if b.kept.is_some() {
        return Err(ApiError::bad_request(
            CODE_KEPT_NOT_FOR_PAGES,
            "a run a page starts is started on no long-lived state: approving bot named none. \
             Nothing was started",
        ));
    }
    if clax_core::capabilities::bot_pays(&in_force) == Some("author") {
        return Err(ApiError::forbidden(
            CODE_AUTHOR_PAYS_UNAVAILABLE,
            "this clax's author pays for the runs its page starts, which Clax cannot bound yet: \
             nothing was started",
        ));
    }
    let view = start_run(
        &s,
        &caller,
        audit,
        id,
        StartBody {
            agent: b.agent,
            request: b.request,
            version: None,
            allow: b.allow,
            kept: None,
        },
        Some(PageStart {
            registration: b.registration,
            owner,
        }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(json!({"run": view}))).into_response())
}

/// Run `rid` on `id`, when the viewer `owner` names started it from a page
/// of the clax; 404 `unknown_run` for any other.
fn page_run(
    st: &clax_store::Store,
    hosted: bool,
    live: bool,
    caller: &Caller,
    id: &ArtifactId,
    owner: &OwnerKey,
    rid: &str,
) -> clax_core::Result<(clax_store::bot_runs::Run, super::bot::RunAccess)> {
    let unknown = || CoreError::invalid("unknown_run", "this page started no such run");
    let (run, access) = match agent_run(st, hosted, live, caller, id, rid) {
        Ok(found) => found,
        Err(CoreError::NotFound) => return Err(unknown()),
        Err(e) => return Err(e),
    };
    let from_page = st
        .run_as_made(&run.id)?
        .and_then(|(_, made)| made.bindings().ok())
        .is_some_and(|b| {
            b.all()
                .iter()
                .any(|b| clax_bot::library::started_by_page(b.scope()).is_some())
        });
    if run.person != owner.viewer || !from_page {
        return Err(unknown());
    }
    Ok((run, access))
}

/// `GET bot/runs/<run>`.
pub async fn get(
    State(s): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, rid) = path(p)?;
    let (id, owner, _) = admitted(&s, &headers, &caller, &aid).await?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let v = s
        .store_call(move |st| {
            let (run, access) = page_run(st, hosted, live, &caller, &id, &owner, &rid)?;
            shown(st, &run, access)
        })
        .await
        .map_err(unknown_run)?;
    Ok(Json(json!({"run": v})))
}

/// `POST bot/runs/<run>/cancel`.
pub async fn cancel(
    State(s): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    audit: DeferredAudit,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (aid, rid) = path(p)?;
    let (id, owner, _) = admitted(&s, &headers, &caller, &aid).await?;
    let (hosted, live) = (s.hosted.is_some(), s.live_ids.contains(id.as_str()));
    let v = s
        .store_call(move |st| {
            let (run, access) = page_run(st, hosted, live, &caller, &id, &owner, &rid)?;
            if !access.controls() {
                return Err(CoreError::invalid(
                    "not_permitted",
                    "only the person this run acts for stops it",
                ));
            }
            let ctx = audit.resolve(st)?;
            let run = st.cancel_run(&ctx, &run.id)?;
            shown(st, &run, access)
        })
        .await
        .map_err(unknown_run)?;
    if let Some(rid) = v["id"].as_str() {
        s.bot.runs.cancelled(rid);
    }
    Ok(Json(json!({"run": v})))
}

/// 404 for `unknown_run`, which the store's invalid would answer 400.
fn unknown_run(e: ApiError) -> ApiError {
    if e.code == "unknown_run" {
        ApiError::new(StatusCode::NOT_FOUND, "unknown_run", e.message)
    } else {
        e
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_page_s_viewer_is_the_owner_or_a_person_never_an_agent() {
        assert_eq!(
            person_of(&Caller::Owner { browser: false }).as_deref(),
            Some(clax_store::roles::OWNER)
        );
        for other in [Caller::Anonymous, Caller::OwnerAgent { session: None }] {
            assert_eq!(person_of(&other), None);
        }
    }

    #[test]
    fn only_a_request_the_site_marked_is_a_page_s() {
        let mut h = HeaderMap::new();
        assert_eq!(from_page(&h).unwrap_err().code, "pages_only");
        h.insert(clax_http::headers::VIA_HEADER, "shell".parse().unwrap());
        assert_eq!(from_page(&h).unwrap_err().code, "pages_only");
        h.insert(clax_http::headers::VIA_HEADER, "page".parse().unwrap());
        assert!(from_page(&h).is_ok());
    }
}
