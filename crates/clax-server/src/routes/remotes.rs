//! A local daemon's remotes (public Clax instances it signed in to) and
//! pushes of its artifacts to them ([`clax_http::public`]).
//!
//! - `GET /api/remotes` lists them; `POST /api/remotes {url, name?,
//!   machine?, kind?, return_to?}` starts a device sign-in there; `POST
//!   /api/remotes/<id>/poll` polls it once; `DELETE /api/remotes/<id>`
//!   forgets one. Adding, polling and removing are the owner's alone (the
//!   CLI by hand or the owner's browser): 403 `not_for_agents` for an
//!   agent.
//! - `GET /api/artifacts/<aid>/remotes` → the artifact's public twins and
//!   the remotes it could go to.
//! - `POST /api/artifacts/<aid>/push {remote?, mode?, version?, auto?,
//!   question_id?}` pushes it. The owner pushes at once. An agent of the
//!   owner's pushes only with the owner's approval: its first call asks
//!   the owner a question this daemon writes (answered in Clax's browser or
//!   the extension) and answers 202 `{status: "approval_pending",
//!   question_id}`; the call again with that `question_id` pushes when the
//!   owner chose to publish, and 403 `not_approved` when they did not. A
//!   link the owner let follow new versions ("Publish and push new
//!   versions") takes an agent's push of a new version without asking.
//!   Mode `app` with a `version` is the Clax app's publish of that one
//!   version ([`Mode::App`]); its other routes to the public copy are
//!   `crate::routes::remote_apps`'.
//!
//! A hosted daemon has no remotes: every route answers 404 there. Every
//! route is refused to another machine's agents (`DeniedToGrants`).

use super::artifacts::{body, path};
use crate::public::{self, Mode, SignIn};
use axum::Json;
use axum::extract::rejection::{JsonRejection, PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use clax_core::questions::{QOption, Question};
use clax_core::{ArtifactId, CoreError};
use clax_http::agent::DeniedToGrants;
use clax_http::audit::DeferredAudit;
use clax_http::auth::Caller;
use clax_http::confirm::{Confirming, Decision, require_confirmation};
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::identity::Identity;
use clax_http::state::AppState;
use clax_http::viewer::SameOrigin;
use clax_store::linked::OutboxRow;
use clax_store::questions::{NewQuestion, Source, Status};
use clax_store::remotes::Remote;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// The approval question's options.
pub const PUBLISH_ONCE: &str = "Publish";
pub const PUBLISH_FOLLOW: &str = "Publish and push new versions";
pub const DONT_PUBLISH: &str = "Don't publish";

/// 404 on a hosted daemon, which has no remotes.
pub(super) fn local_only(s: &AppState) -> Result<(), ApiError> {
    if s.hosted.is_some() {
        Err(ApiError::not_found())
    } else {
        Ok(())
    }
}

/// Who asks: the owner by hand, or an agent of the owner's (with its
/// session, when it names one). Anyone else is refused.
pub(super) enum Asker {
    Owner,
    Agent(Option<String>),
}

pub(super) async fn asker(s: &AppState, d: &DeniedToGrants) -> Result<Asker, ApiError> {
    match d.caller(s).await? {
        Caller::Owner { .. } => Ok(Asker::Owner),
        Caller::OwnerAgent { session } => Ok(Asker::Agent(session)),
        Caller::Anonymous => Err(ApiError::unauthorized()),
        _ => Err(ApiError::forbidden(
            "forbidden",
            "publishing to a public Clax is the owner's",
        )),
    }
}

/// A remote as the routes show it: never its token or device code.
fn remote_view(r: &Remote) -> Value {
    json!(r)
}

/// [`remote_view`] for `asker`: an agent never sees a waiting sign-in's
/// user code or approval page, which are the person's to use.
fn remote_view_for(r: &Remote, asker: &Asker) -> Value {
    let mut v = remote_view(r);
    if matches!(asker, Asker::Agent(_))
        && let Some(o) = v.as_object_mut()
    {
        o.remove("user_code");
        o.remove("verification_url");
    }
    v
}

/// `GET /api/remotes` → `{remotes}`, oldest first. An agent's list leaves
/// out a waiting sign-in's `user_code` and `verification_url`.
pub async fn list(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    who.require_owner("publishes to a public Clax")?;
    let by = asker(&s, &d).await?;
    let rs = s.store_call(|st| st.remotes()).await?;
    Ok(Json(
        json!({"remotes": rs.iter().map(|r| remote_view_for(r, &by)).collect::<Vec<_>>()}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddBody {
    /// The public Clax's origin (`https://clax.example`; the scheme may be
    /// left out).
    url: String,
    /// Its short name here; its host when absent.
    #[serde(default)]
    name: Option<String>,
    /// What its approval page calls this machine; `Clax on <host name>`
    /// when absent.
    #[serde(default)]
    machine: Option<String>,
    /// What signs in: `clax-app` for the Clax app, whose token the remote
    /// marks as the person's own device; absent for a daemon.
    #[serde(default)]
    kind: Option<String>,
    /// The page of this daemon's the approval page sends the person back to
    /// once they decide: a path (`/a/<id>?publish=1`) ([`return_address`]).
    #[serde(default)]
    return_to: Option<String>,
}

/// `path` made absolute against the shell origin the request came to (its
/// `Host`, `http://localhost:<port>` or `http://127.0.0.1:<port>`), for a
/// public Clax to send the person back to once they decide; `None` when
/// the request came to another host, so the sign-in goes on without it.
///
/// # Errors
/// 400 `invalid_args` when `path` is not a path on this origin
/// ([`clax_http::site_access::safe_next`]).
pub(super) fn return_address(
    s: &AppState,
    headers: &HeaderMap,
    path: &str,
) -> Result<Option<String>, ApiError> {
    use clax_http::site_access as sa;
    if sa::safe_next(path) != path {
        return Err(ApiError::bad_request(
            "invalid_args",
            "return_to is a path on this Clax, starting with one /",
        ));
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let origin = format!("http://{host}");
    if !sa::shell_origins(s, host).contains(&origin) {
        return Ok(None);
    }
    Ok(clax_http::loopback::loopback_return(&format!(
        "{origin}{path}"
    )))
}

/// `POST /api/remotes {url, name?, machine?, kind?, return_to?}` (the
/// owner) → 201 `{remote, user_code, verification_url, expires_at,
/// interval, return_to_kept}`: a device sign-in started at `url`. Open
/// `verification_url` (signed in there), check the user code and approve;
/// then poll. `kind` `clax-app` (the only kind) names the sign-in as the
/// Clax app's, which the approval page says may manage the sharing of the
/// person's artifacts. `return_to`, a path here, is the page the approval
/// page sends the person back to once they decide ([`return_address`]);
/// `return_to_kept` says whether it will (false without one, at another
/// host, or at a public Clax that refused the field). 400 `invalid_args`
/// for a URL that is not a public origin, another kind or a `return_to`
/// that is not a path; 400 `remote_exists` for one signed in to already;
/// 502 for a remote that refused or could not be reached. While an agent
/// session is live, the token's call waits for a click in the owner's
/// browser before it reaches the remote: 202 `confirmation_pending`
/// ([`clax_http::confirm`]).
pub async fn add(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    by: Confirming,
    headers: HeaderMap,
    req: Result<Json<AddBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    local_only(&s)?;
    d.refuse_agents()?;
    who.require_owner("publishes to a public Clax")?;
    asker(&s, &d).await?;
    let b = body(req)?;
    if b.kind
        .as_deref()
        .is_some_and(|k| k != clax_store::device::CLAX_APP_KIND)
    {
        return Err(ApiError::bad_request(
            "invalid_args",
            "kind is clax-app or absent",
        ));
    }
    let return_to = match b.return_to.as_deref() {
        Some(p) => return_address(&s, &headers, p)?,
        None => None,
    };
    let origin = public::origin_of(&b.url)?;
    let decision = Decision::Connect {
        origin: origin.clone(),
        name: b.name.clone(),
        machine: b.machine.clone(),
    };
    require_confirmation(&s, &d.caller(&s).await?, &by, decision).await?;
    let (r, return_to_kept) = start_add(
        &s,
        origin,
        b.name,
        b.machine,
        b.kind.as_deref(),
        return_to.as_deref(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(sign_in_view(&r, return_to_kept))).into_response())
}

/// What `POST /api/remotes` answers for the sign-in of pending remote `r`:
/// `{remote, user_code, verification_url, expires_at, interval,
/// return_to_kept}`.
pub(super) fn sign_in_view(r: &Remote, return_to_kept: bool) -> Value {
    json!({
        "remote": remote_view(r),
        "user_code": r.user_code,
        "verification_url": r.verification_url,
        "expires_at": r.sign_in_expires_at,
        "interval": r.poll_interval_s,
        "return_to_kept": return_to_kept,
    })
}

/// The owner's add, once its caller is checked: starts a device sign-in
/// at `origin` (normalized, [`public::origin_of`]) naming this machine
/// `machine` (its host name when absent) and keeps the remote, named
/// `name` (its host when absent), waiting for it. Also the Connect of a
/// connection request (`crate::routes::remote_requests`). The pending
/// remote, and whether the remote kept `return_to`.
///
/// # Errors
/// 400 `remote_exists` for an origin signed in to already, or a name
/// taken; the remote's ([`public::start_sign_in`]).
pub(super) async fn start_add(
    s: &AppState,
    origin: String,
    name: Option<String>,
    machine: Option<String>,
    kind: Option<&str>,
    return_to: Option<&str>,
) -> Result<(Remote, bool), ApiError> {
    let name = name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| public::default_name(&origin));
    let machine = machine
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(public::machine_name);
    let o2 = origin.clone();
    if let Some(r) = s.store_call(move |st| st.find_remote(&o2)).await?
        && r.status == "connected"
    {
        return Err(ApiError::bad_request(
            "remote_exists",
            format!(
                "this Clax is signed in to {origin} already as {}: remove it first to sign in again",
                r.person_name.as_deref().unwrap_or("someone")
            ),
        ));
    }
    let (sign_in, return_to_kept) = clax_rt::sendable(public::start_sign_in(
        &origin,
        &machine,
        kind,
        return_to,
        s.remote_deadline,
    ))
    .await?;
    // What the token will read threads as there: a device's unfiltered,
    // an agent token's filtered by the person's approvals.
    let kind = match kind {
        Some(clax_store::remotes::CLIENT_KIND_APP) => clax_store::remotes::CLIENT_KIND_APP,
        _ => clax_store::remotes::CLIENT_KIND_AGENT,
    };
    let r = s
        .store_call(move |st| {
            let r = st.add_pending_remote(&origin, &name, &sign_in)?;
            st.set_remote_client_kind(&r.id, kind)?;
            Ok(r)
        })
        .await?;
    Ok((r, return_to_kept))
}

/// The remote `key` names: its ID, name or origin.
///
/// # Errors
/// 404 `no_remote`.
pub(super) async fn remote_named(s: &AppState, key: &str) -> Result<Remote, ApiError> {
    let k = key.trim().trim_end_matches('/').to_string();
    s.store_call(move |st| st.find_remote(&k))
        .await?
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "no_remote",
                format!(
                    "no remote is named '{}': `clax remote list` names them",
                    key.trim()
                ),
            )
        })
}

/// `POST /api/remotes/<id or name>/poll` (the owner) → `{remote, status}`,
/// `status` `pending` (poll again after the remote's interval),
/// `connected`, or `denied` / `expired` (a new remote is forgotten: add it
/// again; one that was signed out is signed out again, its links kept). 400 `not_pending` for a remote connected already.
pub async fn poll(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    d.refuse_agents()?;
    who.require_owner("publishes to a public Clax")?;
    asker(&s, &d).await?;
    let r = remote_named(&s, &path(id)?).await?;
    // One poll of a sign-in at a time, as a connection request's driver
    // polls (`super::remote_requests`): a second never spends a used code.
    let lock = s.remote_drivers.connect_lock(&r.origin);
    let _one = lock.lock().await;
    let (status, shown) = match clax_rt::sendable(public::poll_sign_in(&s, &r)).await? {
        SignIn::Waiting => ("pending", r),
        SignIn::Refused("access_denied") => ("denied", r),
        SignIn::Refused(_) => ("expired", r),
        SignIn::Connected(c) => {
            owner_only(&s.home);
            ("connected", *c)
        }
    };
    Ok(Json(
        json!({"remote": remote_view(&shown), "status": status}),
    ))
}

/// Keeps the home that now holds an outbound agent token its user's alone:
/// the root 0700 and the database's files 0600 (a home made by an older
/// Clax, or copied in, may be readable by others). Native unix only.
pub(super) fn owner_only(home: &clax_core::Home) {
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    {
        use std::os::unix::fs::PermissionsExt;
        let set = |p: &std::path::Path, mode: u32| {
            if let Ok(m) = std::fs::metadata(p)
                && m.permissions().mode() & 0o777 != mode
                && let Err(e) = std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
            {
                tracing::warn!(path = %p.display(), "cannot make it the owner's alone: {e}");
            }
        };
        set(home.root(), 0o700);
        let db = home.db_path();
        for suffix in ["", "-wal", "-shm"] {
            let mut p = db.clone().into_os_string();
            p.push(suffix);
            set(std::path::Path::new(&p), 0o600);
        }
    }
    #[cfg(not(all(unix, not(target_arch = "wasm32"))))]
    let _ = home;
}

/// `DELETE /api/remotes/<id or name>` (the owner) → `{remote, revoked}`:
/// revokes its agent token there (`revoked`: whether the remote did) and
/// forgets it, with its artifacts' links. A token the remote could not
/// revoke (unreachable, or revoked there already) stays until revoked on
/// its People page.
pub async fn remove(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    id: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    d.refuse_agents()?;
    who.require_owner("publishes to a public Clax")?;
    asker(&s, &d).await?;
    let r = remote_named(&s, &path(id)?).await?;
    let id = r.id.clone();
    let token = s.store_call(move |st| st.remote_token(&id)).await?;
    let revoked = match token {
        Some(t) => match clax_rt::sendable(public::revoke(&r, t)).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(remote = r.name.as_str(), code = e.code, "token not revoked");
                false
            }
        },
        None => false,
    };
    let id = r.id.clone();
    let r = s.store_call(move |st| st.remove_remote(&id)).await?;
    s.linked.clear_remote_state(&r.id);
    s.linked.links_changed();
    Ok(Json(json!({"remote": remote_view(&r), "revoked": revoked})))
}

#[derive(Deserialize, Default)]
pub struct RemotesQuery {
    /// When `true`, performs a best-effort bounded live probe of each
    /// connected link's remote version and remote thread differences before
    /// computing unified link state.
    #[serde(default)]
    refresh: bool,
}

/// Builds the link summary JSON objects for artifact `aid`, all remotes, and
/// any unsent writes left behind by ended links. When `refresh` is `true`,
/// performs a bounded live probe of each connected link first.
async fn link_views(
    s: &AppState,
    aid: &ArtifactId,
    refresh: bool,
) -> Result<(Vec<Value>, Vec<Remote>, Vec<OutboxRow>), ApiError> {
    let id = aid.clone();
    let (links, remotes, current, outbox, unsent, questions, ahead_by_remote) = s
        .store_call(move |st| {
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let links = st.remote_links(id.as_str())?;
            let mut outbox = Vec::new();
            let mut questions = Vec::new();
            let mut ahead_by_remote = HashMap::new();
            for l in &links {
                outbox.extend(
                    st.outbox_of(&l.remote_id)?
                        .into_iter()
                        .filter(|o| o.artifact_id == id.as_str()),
                );
                questions.extend(
                    st.live_linked_questions(&l.remote_id)?
                        .into_iter()
                        .filter(|q| {
                            q.artifact_id == id.as_str()
                                && q.status == "open"
                                && q.failed_at.is_some()
                        }),
                );
                ahead_by_remote.insert(
                    l.remote_id.clone(),
                    st.threads_ahead_count(id.as_str(), &l.remote_id)?,
                );
            }
            Ok((
                links,
                st.remotes()?,
                a.current_version,
                outbox,
                st.unsent_of(id.as_str())?,
                questions,
                ahead_by_remote,
            ))
        })
        .await?;
    if refresh {
        for l in &links {
            if let Some(r) = remotes
                .iter()
                .find(|r| r.id == l.remote_id && r.status == "connected")
            {
                let _ = clax_rt::sendable(crate::linked::probe_link(s, l, r)).await;
            }
        }
    }
    let views: Vec<Value> = links
        .iter()
        .map(|l| {
            let r = remotes.iter().find(|r| r.id == l.remote_id);
            let mine = outbox.iter().filter(|o| o.remote_id == l.remote_id);
            let failed = mine.clone().filter(|o| o.failed_at.is_some()).count();
            let pending = mine.count() - failed;
            let failed_questions = questions
                .iter()
                .filter(|q| q.remote_id == l.remote_id)
                .count();
            let rs = s.linked.remote_state(&l.artifact_id, &l.remote_id);
            let versions_ahead = if l.followed {
                0
            } else {
                current.saturating_sub(l.pushed_n)
            };
            let versions_behind = if l.followed {
                0
            } else {
                rs.remote_current_version
                    .unwrap_or(l.remote_n)
                    .saturating_sub(l.remote_n)
            };
            let threads_ahead = ahead_by_remote.get(&l.remote_id).copied().unwrap_or(0);
            let threads_behind = rs.threads_behind;
            let state = clax_realtime::linked::link_state(
                versions_ahead,
                versions_behind,
                threads_ahead,
                threads_behind,
            );
            json!({
                "remote_id": l.remote_id,
                "remote_name": r.map(|r| r.name.clone()),
                "origin": r.map(|r| r.origin.clone()),
                "remote_status": r.map(|r| r.status.clone()),
                "remote_artifact_id": l.remote_artifact_id,
                "url": l.url,
                "pushed_n": l.pushed_n,
                "remote_n": l.remote_n,
                "auto": l.auto,
                "behind": versions_ahead,
                "state": state,
                "versions_ahead": versions_ahead,
                "versions_behind": versions_behind,
                "threads_ahead": threads_ahead,
                "threads_behind": threads_behind,
                "pushed_at": l.pushed_at,
                "download_only": l.download_only,
                "sync": s.linked.status(&l.remote_id),
                "read_error": s.linked.read_error(&l.artifact_id, &l.remote_id),
                "pending": pending,
                "failed": failed,
                "failed_questions": failed_questions,
            })
        })
        .collect();
    Ok((views, remotes, unsent))
}

/// `GET /api/artifacts/<aid>/remotes[?refresh=true]` → `{links: [{remote_id,
/// remote_name, origin, remote_status, url, pushed_n, remote_n, auto, behind,
/// state, versions_ahead, versions_behind, threads_ahead, threads_behind,
/// download_only, sync, read_error, pending, failed, failed_questions}],
/// remotes, unsent}`: the artifact's public twins (`remote_status`: its
/// remote's, `signed_out` when the remote refused this Clax's token and
/// pushes and linked threads wait for a new sign-in; `behind` /
/// `versions_ahead`: local versions not pushed yet; `versions_behind`: remote
/// versions past `remote_n`; `threads_ahead`: local threads with unsent writes;
/// `threads_behind`: remote threads differing from local; `state`: unified
/// `"in_sync" | "ahead" | "behind" | "diverged"`; `download_only`: local
/// threads stay local; `sync`: how its remote's linked-threads sync stands,
/// with `unreachable_since`; `read_error`: what the last cycle could not read
/// of this link's threads, `null` when it read them all; `pending` and
/// `failed`: its writes waiting to go up, and those not sent;
/// `failed_questions`: its open questions whose copies were not sent, which
/// Retry sends too), every connected remote, and `unsent`: the writes not sent
/// before a link of the artifact ended (never sent, even once it is linked to
/// that remote again), which the owner may drop
/// (`POST /api/artifacts/<aid>/unsent:drop`).
pub async fn for_artifact(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    aid: Result<Path<String>, PathRejection>,
    q: Result<Query<RemotesQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    who.require_owner("publishes to a public Clax")?;
    asker(&s, &d).await?;
    let id = parse_id(&path(aid)?)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let (links, remotes, unsent) = link_views(&s, &id, q.refresh).await?;
    let connected: Vec<Value> = remotes
        .iter()
        .filter(|r| r.status == "connected")
        .map(remote_view)
        .collect();
    Ok(Json(
        json!({"links": links, "remotes": connected, "unsent": unsent}),
    ))
}

/// The link of `aid` on the remote `rid` names (its ID, name or origin),
/// for the owner.
async fn owned_link(
    s: &AppState,
    d: &DeniedToGrants,
    who: &Identity,
    aid: Result<Path<(String, String)>, PathRejection>,
) -> Result<(ArtifactId, Remote), ApiError> {
    local_only(s)?;
    d.refuse_agents()?;
    who.require_owner("links to a public Clax")?;
    if !matches!(asker(s, d).await?, Asker::Owner) {
        return Err(ApiError::forbidden(
            "forbidden",
            "a link's settings are the owner's",
        ));
    }
    let (aid, rid) = path(aid)?;
    let id = parse_id(&aid)?;
    let r = remote_named(s, &rid).await?;
    let (a2, r2) = (id.as_str().to_string(), r.id.clone());
    s.store_call(move |st| st.remote_link(&a2, &r2))
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok((id, r))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkPatch {
    /// Local threads stay local; replies and resolves on linked threads
    /// still go up.
    download_only: bool,
}

/// `PATCH /api/artifacts/<aid>/remotes/<remote> {download_only}` (the
/// owner) → `{download_only}`: makes the link download only, or two-way
/// again. 404 for no such link.
pub async fn patch_link(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    p: Result<Path<(String, String)>, PathRejection>,
    req: Result<Json<LinkPatch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (id, r) = owned_link(&s, &d, &who, p).await?;
    let b = body(req)?;
    let on = b.download_only;
    let rid = r.id.clone();
    s.store_call(move |st| st.set_link_download_only(id.as_str(), &rid, on))
        .await?;
    s.linked.kick(Some(&r.id));
    Ok(Json(json!({"download_only": on})))
}

/// `DELETE /api/artifacts/<aid>/remotes/<remote>` (the owner) → `{unlinked:
/// true, unsent}`: ends the link. Its public copy stays there; its mirrored
/// threads stay here as read-only history, and its writes not sent yet
/// (`unsent`) wait for the owner to drop them.
pub async fn unlink(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (id, r) = owned_link(&s, &d, &who, p).await?;
    let aid_str = id.as_str().to_string();
    let rid = r.id.clone();
    let unsent = s
        .store_call(move |st| {
            st.unlink_remote(id.as_str(), &rid)?;
            st.unsent_of(id.as_str())
        })
        .await?;
    s.linked.clear_link_state(&aid_str, &r.id);
    s.linked.links_changed();
    Ok(Json(json!({"unlinked": true, "unsent": unsent})))
}

/// `POST /api/artifacts/<aid>/remotes/<remote>/retry` (the owner) →
/// `{retried}`: tries the link's writes and question copies not sent
/// again now.
pub async fn retry(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    p: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (id, r) = owned_link(&s, &d, &who, p).await?;
    let rid = r.id.clone();
    let n = s
        .store_call(move |st| {
            Ok(st.outbox_retry(&rid, Some(id.as_str()))?
                + st.linked_questions_retry(&rid, Some(id.as_str()))?)
        })
        .await?;
    // Their threads read as sending again, in every open tab, before the
    // sync tries them.
    crate::linked::publish_outbox(&s, &r.id).await;
    s.linked.retry(&r.id);
    Ok(Json(json!({"retried": n})))
}

/// `POST /api/artifacts/<aid>/unsent:drop` (the owner) → `{dropped}`: drops
/// the writes not sent before a link of the artifact ended,
/// once the owner confirms.
pub async fn drop_unsent(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    aid: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    local_only(&s)?;
    d.refuse_agents()?;
    who.require_owner("links to a public Clax")?;
    if !matches!(asker(&s, &d).await?, Asker::Owner) {
        return Err(ApiError::forbidden(
            "forbidden",
            "dropping unsent comments is the owner's",
        ));
    }
    let id = parse_id(&path(aid)?)?;
    let n = s.store_call(move |st| st.drop_unsent(id.as_str())).await?;
    Ok(Json(json!({"dropped": n})))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct PushBody {
    /// The remote's ID, name or origin; the only connected one when absent.
    #[serde(default)]
    remote: Option<String>,
    /// `update` (the default), `new`, `fork` or `app`.
    #[serde(default)]
    mode: Option<String>,
    /// The local version mode `app` publishes, and no other mode names.
    #[serde(default)]
    version: Option<u32>,
    /// The owner's: let agents push new versions of it without asking.
    #[serde(default)]
    auto: Option<bool>,
    /// Mode `app`'s, when it makes a new public copy: the public artifact
    /// there it comes from, recorded as its lineage.
    #[serde(default)]
    forked_from: Option<String>,
    /// Mode `app`'s, when it makes a new public copy: that copy's name
    /// there, in place of the local artifact's.
    #[serde(default)]
    title: Option<String>,
    /// An agent's: the approval question its first call was answered.
    #[serde(default)]
    question_id: Option<String>,
}

/// The remote a push names, or the only connected one, or else the only
/// remote there is (so a push to it says why it waits).
///
/// # Errors
/// 404 `no_remote`; 400 `remote_required` for several connected and none
/// named; 400 `not_connected` while its sign-in waits; 502
/// `remote_signed_out` once it refused this Clax's token.
pub(super) async fn push_target(s: &AppState, key: Option<String>) -> Result<Remote, ApiError> {
    let r = match key {
        Some(k) => remote_named(s, &k).await?,
        None => {
            let all = s.store_call(|st| st.remotes()).await?;
            let connected: Vec<&Remote> = all.iter().filter(|r| r.status == "connected").collect();
            match (connected.as_slice(), all.as_slice()) {
                ([one], _) => (*one).clone(),
                ([], [only]) => only.clone(),
                ([], _) => {
                    return Err(ApiError::new(
                        StatusCode::NOT_FOUND,
                        "no_remote",
                        "this Clax is signed in to no public Clax: add one with `clax remote add <url>`",
                    ));
                }
                _ => {
                    return Err(ApiError::bad_request(
                        "remote_required",
                        "this Clax is signed in to several public Clax instances: name one",
                    ));
                }
            }
        }
    };
    if r.status == "signed_out" {
        return Err(public::signed_out(&r.origin));
    }
    if r.status != "connected" {
        return Err(ApiError::bad_request(
            "not_connected",
            format!(
                "the sign-in to {} is not finished: approve it there, then poll",
                r.origin
            ),
        ));
    }
    Ok(r)
}

/// `POST /api/artifacts/<aid>/push {remote?, mode?, version?, auto?,
/// forked_from?, title?, question_id?}` → `{status: "pushed", url, remote, link, pushed: [{n,
/// remote_n}], assets_not_pushed}`, or for an agent waiting on the owner 202
/// `{status: "approval_pending", question_id, inbox_url}` (see the module
/// docs). Refusals: 404 `no_remote`; 400 `remote_required`,
/// `not_connected` (its sign-in waits), `live_page`, `no_link`; 502
/// `remote_signed_out` for a remote that refused this Clax's token (now or
/// before); 403 `not_approved` (the owner
/// declined, or answered outside Clax's browser and extension); 409
/// `approval_used` for an approval spent already; 409 `remote_moved` when
/// the public copy has versions this Clax did not push (push with `mode`
/// `new` or `fork`); 502 for the remote's own refusals. Mode `app` (the
/// owner's alone, 403 `forbidden` for an agent) publishes local version
/// `version` alone as the public copy's next version
/// ([`Mode::App`]): 404 `not_found` for no such version, 400 `uses_assets`
/// for files that name an asset's address here; with `forked_from` (a
/// public artifact's ID there) the new public copy it makes records that
/// lineage, and with `title` it takes that name (400 `invalid_args` for
/// either with another mode or an app linked there, and for an empty
/// title). While an agent session is live, the owner's push made with
/// the token alone waits for a click in their browser: 202
/// `confirmation_pending` ([`clax_http::confirm`]).
pub async fn push(
    State(s): State<AppState>,
    d: DeniedToGrants,
    who: Identity,
    _o: SameOrigin,
    by: Confirming,
    audit: DeferredAudit,
    aid: Result<Path<String>, PathRejection>,
    req: Result<Json<PushBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    local_only(&s)?;
    who.require_owner("publishes to a public Clax")?;
    let asking = asker(&s, &d).await?;
    // An agent's CLI (an agent channel with no session) asks no one: it is
    // refused before anything else, and pointed at the tool that asks.
    if let Asker::Agent(None) = asking {
        return Err(ApiError::bad_request(
            "no_session",
            "an agent publishes with the publish_public tool, which asks the owner first",
        ));
    }
    let id = parse_id(&path(aid)?)?;
    let b = body(req)?;
    let mode = Mode::parse(b.mode.as_deref(), b.version)?;
    if matches!(mode, Mode::App { .. }) && !matches!(asking, Asker::Owner) {
        return Err(ApiError::forbidden(
            "forbidden",
            "an app's publish is the owner's, in the Clax app",
        ));
    }
    let forked_from = b.forked_from.as_deref().map(parse_id).transpose()?;
    if (forked_from.is_some() || b.title.is_some()) && !matches!(mode, Mode::App { .. }) {
        return Err(ApiError::bad_request(
            "invalid_args",
            "forked_from and title name a new app's public copy: mode app alone takes them",
        ));
    }
    if b.title.as_deref().is_some_and(|t| t.trim().is_empty()) {
        return Err(ApiError::bad_request(
            "invalid_args",
            "a public copy's title is not empty",
        ));
    }
    let new = public::NewCopy {
        forked_from,
        title: b.title.clone(),
    };
    let remote = push_target(&s, b.remote.clone()).await?;
    if let Asker::Owner = asking {
        let decision = Decision::Push {
            artifact_id: id.as_str().to_string(),
            remote_id: remote.id.clone(),
            mode: match b.version {
                Some(n) => format!("{}@{n}", b.mode.as_deref().unwrap_or("update")),
                None => b.mode.clone().unwrap_or_else(|| "update".into()),
            },
            auto: b.auto,
            forked_from: b.forked_from.clone(),
            title: b.title.clone(),
        };
        require_confirmation(&s, &d.caller(&s).await?, &by, decision).await?;
    }
    let (auto, upto, consume) = match asking {
        Asker::Owner => (b.auto, None, None),
        Asker::Agent(session) => {
            if b.auto.is_some() {
                return Err(ApiError::bad_request(
                    "invalid_args",
                    "auto is the owner's to choose, when they approve",
                ));
            }
            let Some(sid) = session else {
                unreachable!("refused above");
            };
            match approval(&s, audit, &id, &remote, &sid, mode, b.question_id).await? {
                Approval::Pending(qid) => {
                    return Ok((
                        StatusCode::ACCEPTED,
                        Json(json!({
                            "status": "approval_pending",
                            "question_id": qid,
                            "inbox_url": format!("{}/inbox?q={qid}", s.browser_base),
                            "remote": remote_view(&remote),
                        })),
                    )
                        .into_response());
                }
                Approval::Granted {
                    auto,
                    upto,
                    consume,
                } => (auto, upto, consume),
            }
        }
    };
    let pushed =
        clax_rt::sendable(public::push_from(&s, &id, &remote, mode, auto, upto, new)).await?;
    if let Some((qid, _guard)) = consume {
        s.store_call(move |st| st.use_push_approval(&qid)).await?;
    }
    let (views, _, _) = link_views(&s, &id, false).await?;
    let link_state = views
        .into_iter()
        .find(|v| v["remote_id"].as_str() == Some(pushed.link.remote_id.as_str()))
        .map(|v| {
            json!({
                "state": v["state"],
                "versions_ahead": v["versions_ahead"],
                "versions_behind": v["versions_behind"],
                "threads_ahead": v["threads_ahead"],
                "threads_behind": v["threads_behind"],
                "pending": v["pending"],
                "failed": v["failed"],
                "failed_questions": v["failed_questions"],
                "unreachable_since": v["sync"]["unreachable_since"],
                "read_error": v["read_error"],
            })
        });
    Ok(Json(json!({
        "status": "pushed",
        "url": pushed.link.url,
        "remote": remote_view(&remote),
        "link": pushed.link,
        "link_state": link_state,
        "pushed": pushed.versions.iter().map(|(n, r)| json!({"n": n, "remote_n": r})).collect::<Vec<_>>(),
        "assets_not_pushed": pushed.assets_not_pushed,
    }))
    .into_response())
}

type ApprovalLocks = std::sync::Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>;

/// Serializes concurrent pushes presenting the same approval `question_id`
/// so a succeeded push spends the approval once and a failed push leaves it
/// reusable. Lock order is strictly `approval_lock` → `public::push_lock`.
fn approval_lock(qid: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::LazyLock<ApprovalLocks> = std::sync::LazyLock::new(Default::default);
    let mut m = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|_, l| std::sync::Arc::strong_count(l) > 1);
    m.entry(qid.to_string()).or_default().clone()
}

enum Approval {
    /// The owner has yet to answer question `0`.
    Pending(String),
    /// The owner approved; `auto` = `Some(true)` lets agents push new versions
    /// without asking from now on. `upto` caps the versions pushed. `consume`
    /// holds the `question_id` and its approval lock guard so the approval is
    /// spent only after `public::push_from` returns `Ok`.
    Granted {
        auto: Option<bool>,
        upto: Option<u32>,
        consume: Option<(String, tokio::sync::OwnedMutexGuard<()>)>,
    },
}

/// Whether agent session `sid` may push `aid` to `remote` now: a link that
/// follows new versions (an update), or the owner's answer to the approval
/// question `qid` (or an existing unused affirmative approval when `qid` is
/// omitted after a failed push); else a question for the owner (one per
/// session, artifact and remote while it waits).
async fn approval(
    s: &AppState,
    audit: DeferredAudit,
    aid: &ArtifactId,
    remote: &Remote,
    sid: &str,
    mode: Mode,
    qid: Option<String>,
) -> Result<Approval, ApiError> {
    let (a2, r2) = (aid.as_str().to_string(), remote.id.clone());
    let link = s.store_call(move |st| st.remote_link(&a2, &r2)).await?;
    if mode == Mode::Update && link.as_ref().is_some_and(|l| l.auto) {
        return Ok(Approval::Granted {
            auto: None,
            upto: None,
            consume: None,
        });
    }
    let qid = match qid {
        Some(qid) => qid,
        None => {
            let (sid2, a2, r2) = (sid.to_string(), aid.as_str().to_string(), remote.id.clone());
            let ready = s
                .store_call(move |st| {
                    let Some(existing) = st.open_push_approval(&sid2, &a2, &r2)? else {
                        return Ok(None);
                    };
                    let Some(q) = st.question(&existing)? else {
                        return Ok(None);
                    };
                    let approved = q.status == Status::Answered
                        && matches!(q.answered_via.as_deref(), Some("shell" | "extension"))
                        && matches!(
                            q.answers
                                .as_ref()
                                .and_then(|a| a.first())
                                .and_then(|a| a.selected.first())
                                .map(String::as_str),
                            Some(PUBLISH_ONCE | PUBLISH_FOLLOW)
                        );
                    Ok(approved.then_some(existing))
                })
                .await?;
            match ready {
                Some(existing) => existing,
                None => return ask_owner(s, audit, aid, remote, sid).await,
            }
        }
    };
    let guard = approval_lock(&qid).lock_owned().await;
    let (q2, sid2) = (qid.clone(), sid.to_string());
    let (pa, q) = s
        .store_call(move |st| {
            Ok((
                st.push_approval(&q2)?,
                st.question(&q2)?.filter(|q| q.session_id == sid2),
            ))
        })
        .await?;
    let (Some(pa), Some(q)) = (pa, q) else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_question",
            "no approval of this session's has this question ID: push without question_id to ask",
        ));
    };
    if pa.artifact_id != aid.as_str() || pa.remote_id != remote.id {
        return Err(ApiError::bad_request(
            "invalid_args",
            "this approval is for another artifact or remote",
        ));
    }
    if pa.used_at.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "approval_used",
            "this approval was used: push without question_id to ask again",
        ));
    }
    if q.status == Status::Open {
        return Ok(Approval::Pending(qid));
    }
    if q.status != Status::Answered {
        return refuse_approval(s, &qid, "they skipped the question").await;
    }
    // Only a person's own answer counts: Clax's browser or the extension,
    // never the daemon token an agent holds too.
    if !matches!(q.answered_via.as_deref(), Some("shell" | "extension")) {
        return refuse_approval(s, &qid, "answer it in Clax in the browser").await;
    }
    let choice = q
        .answers
        .as_ref()
        .and_then(|a| a.first())
        .and_then(|a| a.selected.first())
        .cloned()
        .unwrap_or_default();
    match choice.as_str() {
        PUBLISH_ONCE => Ok(Approval::Granted {
            auto: Some(false),
            upto: Some(pa.upto),
            consume: Some((qid, guard)),
        }),
        PUBLISH_FOLLOW => {
            // Persist `auto = true` immediately on an already-linked artifact
            // so a failed push does not lose the owner's follow choice.
            if link.as_ref().is_some_and(|l| !l.auto) {
                let (a2, r2) = (aid.as_str().to_string(), remote.id.clone());
                s.store_call(move |st| st.set_link_auto(&a2, &r2, true))
                    .await?;
            }
            Ok(Approval::Granted {
                auto: Some(true),
                upto: Some(pa.upto),
                consume: Some((qid, guard)),
            })
        }
        _ => refuse_approval(s, &qid, "they chose not to publish").await,
    }
}

/// Consumes a declined, skipped, or non-browser approval immediately so
/// retries must ask the owner anew.
async fn refuse_approval(s: &AppState, qid: &str, why: &'static str) -> Result<Approval, ApiError> {
    let q = qid.to_string();
    let fresh = s.store_call(move |st| st.use_push_approval(&q)).await?;
    if !fresh {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "approval_used",
            "this approval was used: push without question_id to ask again",
        ));
    }
    Err(ApiError::forbidden(
        "not_approved",
        format!("the owner did not approve publishing this artifact: {why}"),
    ))
}

/// Asks the owner whether session `sid` may push `aid` to `remote`: a
/// question this daemon writes, in the owner's inbox beside the artifact.
async fn ask_owner(
    s: &AppState,
    audit: DeferredAudit,
    aid: &ArtifactId,
    remote: &Remote,
    sid: &str,
) -> Result<Approval, ApiError> {
    let (id, r, sid, st8) = (aid.clone(), remote.clone(), sid.to_string(), s.clone());
    let qid = s
        .store_call(move |db| {
            if let Some(q) = db.open_push_approval(&sid, id.as_str(), &r.id)? {
                return Ok(q);
            }
            let a = db.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let link = db.remote_link(id.as_str(), &r.id)?;
            let who = r.person_name.as_deref().unwrap_or("you");
            let question = match &link {
                Some(l) => format!(
                    "Push \"{}\" version {} to its public copy on {}? It is public there as {who}: {}",
                    a.title, a.current_version, r.origin, l.url
                ),
                None => format!(
                    "Publish \"{}\" on {}? Its {} version{} become public there, published as {who}; whoever its link reaches can read it.",
                    a.title,
                    r.origin,
                    a.current_version,
                    if a.current_version == 1 { "" } else { "s" }
                ),
            };
            let opt = |label: &str, description: &str, recommended| QOption {
                label: label.to_string(),
                description: Some(description.to_string()),
                preview: None,
                recommended,
            };
            let questions = vec![Question {
                question,
                header: "Publish".to_string(),
                options: vec![
                    opt(PUBLISH_ONCE, "Push what it has now; ask again for later versions", false),
                    opt(
                        PUBLISH_FOLLOW,
                        "Push now, and push each new version without asking",
                        false,
                    ),
                    opt(DONT_PUBLISH, "Keep it on this machine", false),
                ],
                multi_select: false,
                other: false,
            }];
            let ctx = audit.for_session(db, &sid)?;
            let (row, _) = db.create_question(
                &ctx,
                NewQuestion {
                    session_id: sid.clone(),
                    artifact_id: Some(id.as_str().to_string()),
                    source: Source::Ask,
                    tool_use_id: None,
                    questions,
                    released: false,
                    thread_id: None,
                    in_terminal: false,
                },
            )?;
            db.create_push_approval(&row.id, id.as_str(), &r.id, &sid, a.current_version)?;
            let v = clax_http::views::question::view(db, &row)?;
            clax_http::views::question::announce(&st8, db, &row, v);
            Ok(row.id)
        })
        .await?;
    Ok(Approval::Pending(qid))
}
