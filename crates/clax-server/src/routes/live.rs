//! `/api/live/*` (spec 2026-10-05-chrome-overlay-design §9.2): look up a
//! page URL's live page, and post a comment on a live page with its
//! screenshot and snapshot. Viewer routes: no token, and only from the
//! shell's origin or a script ([`SameOrigin`]).

use super::assets::multipart_error;
use super::threads::held;
use super::threads::{announce_new_thread, mentions_agent, publish_thread};
use axum::Json;
use axum::extract::multipart::MultipartRejection;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Multipart, Query, State};
use axum::http::StatusCode;
use clax_core::audit::AuditCtx;
use clax_core::live::{PageKey, PageUrl, PathPattern, parse_page_url};
use clax_core::model::Artifact;
use clax_core::{Anchor, ArtifactId, CoreError, Event};
use clax_http::error::ApiError;
use clax_http::identity::Identity;
use clax_http::state::AppState;
use clax_http::thread_host::Held;
use clax_http::viewer::{SameOrigin, author};
use clax_http::views::thread::{thread_view, thread_views};
use clax_store::Store;
use clax_store::live::LivePage;
use clax_store::site::{
    KIND_MERGE, KIND_MOVE, KIND_UNMERGE, LiveRule, MAX_REFILE, MoveBy, Refile, Refiled,
};
use clax_store::threads::{NewThread, clip_problem};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// The request cap of `POST /api/live/threads`: an 8 MiB snapshot, a 5 MiB
/// clip, and the rest.
pub const LIVE_THREAD_LIMIT: usize = 24 * 1024 * 1024;
/// The largest snapshot accepted, in bytes.
pub const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;
/// The longest page title kept, in characters: an artifact title's bound.
pub const MAX_TITLE: usize = clax_core::publish::MAX_TITLE_CHARS;

/// `raw` split into its live-page key and route (spec §7). Any `http` or
/// `https` page is one, the daemon's own pages among them: the shell's
/// screens have no comment mode of their own, and commenting on an
/// artifact's view through the extension files its threads on the view's
/// live page, beside the artifact's own.
///
/// # Errors
/// `parse_page_url`'s.
pub(crate) fn page_url(raw: &str) -> Result<PageUrl, ApiError> {
    Ok(parse_page_url(raw)?)
}

/// A title as a page gave it, fit to store (spec §8.3): whitespace
/// collapsed, other control characters and hidden format characters
/// ([`clax_core::text::is_hidden_char`]) dropped, cut to [`MAX_TITLE`]
/// characters, so it passes `clax_core::publish::check_meta_text`;
/// `fallback`, cleaned the same way, when nothing is left.
pub(crate) fn clean_title(t: &str, fallback: &str) -> String {
    let clean = |t: &str| -> String {
        let spaced: String = t
            .chars()
            .filter_map(|c| {
                if c.is_whitespace() {
                    Some(' ')
                } else if c.is_control() || clax_core::text::is_hidden_char(c) {
                    None
                } else {
                    Some(c)
                }
            })
            .collect();
        let t: String = clax_core::anchor::collapse(&spaced)
            .chars()
            .take(MAX_TITLE)
            .collect();
        t.trim_end().to_string()
    };
    let t = clean(t);
    if t.is_empty() { clean(fallback) } else { t }
}

/// The view of a live page the routes answer with: its key, `page_url`,
/// the artifact's title and current version, `url`, its Clax view, and
/// `merged` and `pattern`: whether it is the canonical page of the merge
/// rule `rule` (when `rule`'s pattern is its path), and that pattern.
pub(crate) fn page_view(
    s: &AppState,
    p: &LivePage,
    a: &Artifact,
    rule: Option<&LiveRule>,
) -> Value {
    page_json(s, p, &a.title, a.current_version, rule)
}

/// [`page_view`] from the page's title and current version.
fn page_json(
    s: &AppState,
    p: &LivePage,
    title: &str,
    current_version: u32,
    rule: Option<&LiveRule>,
) -> Value {
    let pattern = rule.map(|r| &r.pattern).filter(|pat| **pat == p.path);
    json!({
        "artifact_id": p.artifact_id,
        "origin": p.origin,
        "path": p.path,
        "page_url": format!("{}{}", p.origin, p.path),
        "title": title,
        "current_version": current_version,
        "url": format!("{}/a/{}", s.browser_base.trim_end_matches('/'), p.artifact_id),
        "merged": pattern.is_some(),
        "pattern": pattern,
    })
}

/// A merge rule as the routes answer with it: its fields and `page_url`,
/// the URL of its canonical page (the origin followed by the pattern).
fn rule_view(r: &LiveRule) -> Value {
    json!({
        "id": r.id,
        "origin": r.origin,
        "pattern": r.pattern,
        "page_url": format!("{}{}", r.origin, r.pattern),
        "created_at": r.created_at,
    })
}

#[derive(Deserialize)]
pub struct PageQuery {
    url: String,
}

/// `GET /api/live/pages?url=`: `{page, route, rule}`, the live page the
/// URL names ([`page_view`], or null; the canonical page when a merge rule
/// maps the URL's path), the URL's route (or null), and that rule
/// ([`rule_view`], or null). Never creates a page.
pub async fn page(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    q: Result<Query<PageQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let pu = page_url(&q.url)?;
    let key = pu.key.clone();
    let live_ids = s.live_ids.clone();
    let (found, rule) = s
        .store_call(move |st| {
            // The extension looks a tab's URL up: its origin is in use.
            touch(&live_ids, st, &key.origin);
            let r = st.resolve_live_key(&key)?;
            let Some(p) = st.find_live_page(&r.key)? else {
                return Ok((None, r.rule));
            };
            let Some(a) = st.get_artifact(&ArtifactId::parse(&p.artifact_id)?)? else {
                return Ok((None, r.rule));
            };
            Ok((Some((p, a)), r.rule))
        })
        .await?;
    Ok(Json(json!({
        "page": found.map(|(p, a)| page_view(&s, &p, &a, rule.as_ref())),
        "route": pu.route,
        "rule": rule.as_ref().map(rule_view),
    })))
}

/// Records that Clax used `origin` (spec §7.2: a joined site is named after
/// its most recently used origin); a failure to record it is only logged.
fn touch(ids: &clax_realtime::live::LiveIds, st: &Store, origin: &str) {
    if let Err(e) = ids.touch(st, origin) {
        tracing::warn!(error = %e, origin, "could not record a joined origin's use");
    }
}

/// The fields of a `POST /api/live/threads`.
#[derive(Default)]
struct Fields {
    url: Option<String>,
    title: Option<String>,
    anchor: Option<String>,
    body: Option<String>,
    clip: Option<Vec<u8>>,
    snapshot: Option<Vec<u8>>,
    pending: Option<Vec<String>>,
    pick_id: Option<String>,
}

/// Whether `s` is a pick ID: 32 lowercase hex digits.
fn is_pick_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `pending` as a multipart field gives it: a JSON array of thread IDs.
fn parse_pending(text: &str) -> Result<Vec<String>, ApiError> {
    serde_json::from_str(text)
        .map_err(|_| ApiError::bad_request("invalid_args", "pending is a JSON array of thread IDs"))
}

/// Reads a `POST /api/live/threads`; any other field than its own, or one
/// given twice, is 400 `invalid_args`.
async fn read_fields(mut mp: Multipart) -> Result<Fields, ApiError> {
    let mut f = Fields::default();
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| multipart_error(e.status(), e.body_text()))?
    {
        let name = field.name().unwrap_or("").to_string();
        let bytes = field
            .bytes()
            .await
            .map_err(|e| multipart_error(e.status(), e.body_text()))?;
        let text = || {
            String::from_utf8(bytes.to_vec()).map_err(|_| {
                ApiError::bad_request("invalid_args", format!("field '{name}' is not UTF-8"))
            })
        };
        let twice = match name.as_str() {
            "url" => f.url.replace(text()?).is_some(),
            "title" => f.title.replace(text()?).is_some(),
            "anchor" => f.anchor.replace(text()?).is_some(),
            "body" => f.body.replace(text()?).is_some(),
            "pending" => f.pending.replace(parse_pending(&text()?)?).is_some(),
            "pick_id" => {
                let pick = text()?;
                if !is_pick_id(&pick) {
                    return Err(ApiError::bad_request(
                        "invalid_args",
                        "pick_id is 32 lowercase hex digits",
                    ));
                }
                f.pick_id.replace(pick).is_some()
            }
            "clip" => f.clip.replace(bytes.to_vec()).is_some(),
            "snapshot" => {
                if bytes.len() > MAX_SNAPSHOT {
                    return Err(ApiError::bad_request(
                        "snapshot_too_large",
                        "a snapshot is at most 8 MiB",
                    ));
                }
                f.snapshot.replace(bytes.to_vec()).is_some()
            }
            _ => {
                return Err(ApiError::bad_request(
                    "invalid_args",
                    format!(
                        "unknown field '{name}': a comment takes url, title, anchor, body, pending, pick_id, clip and snapshot"
                    ),
                ));
            }
        };
        if twice {
            return Err(ApiError::bad_request(
                "invalid_args",
                format!("field '{name}' is given twice"),
            ));
        }
    }
    Ok(f)
}

/// What `POST /api/live/threads` answers with.
struct Answer {
    /// The request made the thread (`false`: a repeat found it).
    made: bool,
    view: Value,
    page: LivePage,
    artifact: Artifact,
    version: u32,
    /// The merge rule whose canonical page it is.
    rule: Option<LiveRule>,
    /// The `@name`s of the comment that reached no live agent.
    unresolved: Vec<String>,
}

/// A repeat of a comment: the thread pick `pick` made on the live page
/// `key`, when it did ([`Store::picked_thread`]).
fn replay(
    st: &Store,
    ctx: &clax_realtime::feedback::FeedbackCtx,
    key: &PageKey,
    pick: &str,
    with_path: bool,
    rule: Option<&LiveRule>,
) -> clax_core::Result<Option<Answer>> {
    let Some((aid, tid)) = st.picked_thread(key, pick)? else {
        return Ok(None);
    };
    let id = ArtifactId::parse(&aid)?;
    let (Some(thread), Some(page), Some(artifact)) = (
        st.get_thread(&tid)?,
        st.live_page_of(&id)?,
        st.get_artifact(&id)?,
    ) else {
        return Ok(None);
    };
    let version = thread.version_n;
    let view = thread_view(st, &thread, ctx.codex_push(), with_path)?;
    Ok(Some(Answer {
        made: false,
        view,
        page,
        artifact,
        version,
        rule: rule.cloned(),
        unresolved: Vec::new(),
    }))
}

/// `POST /api/live/threads` (multipart `url`, `title`, `anchor`, `body`,
/// `pending`, optional `clip`, `snapshot`): finds or creates the live page
/// `url` names (a merge rule's canonical page when one maps its path; the
/// thread then keeps that path as its `live_path`), stores `snapshot` as
/// its next version when it differs from
/// the current one (linking to that version, in its transaction, the
/// threads of `pending` still pending on the page; other addresses stay
/// pending), and creates the thread on that version as the request's
/// viewer, with the anchor's `route` from `url` and `clip` as its
/// screenshot; an `@agent` mention sends it. An `artifact` anchor is
/// refused (`invalid_anchor`): it is made in the Clax view. Answers `201 {thread, page,
/// version, clip_error?, unresolved_mentions?}`; a clip failing
/// `clip_problem` is dropped and reported, and `unresolved_mentions` lists
/// the `@name`s that reached no live agent.
///
/// With `pick_id` (32 lowercase hex digits), a repeat of the request within
/// [`PICK_TTL`](clax_store::live::PICK_TTL) whose pick already made a thread on the page writes and
/// sends nothing and answers `200 {thread, page, version}` with that thread
/// as it is now (`version` is the one it was made on).
pub async fn thread(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    who: Identity,
    audit: AuditCtx,
    mp: Result<Multipart, MultipartRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    // Thread views serve people (spec §7.5): an agent reads a live
    // page's threads through the filtered routes.
    d.refuse_agents()?;
    let mp = mp.map_err(|e| multipart_error(e.status(), e.body_text()))?;
    let f = read_fields(mp).await?;
    let pu = page_url(
        f.url
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("invalid_args", "field 'url' is required"))?,
    )?;
    let mut anchor: Anchor =
        serde_json::from_str(f.anchor.as_deref().ok_or_else(|| {
            ApiError::bad_request("invalid_anchor", "field 'anchor' is required")
        })?)
        .map_err(|e| ApiError::bad_request("invalid_anchor", e.to_string()))?;
    if anchor.is_whole() {
        return Err(ApiError::bad_request(
            "invalid_anchor",
            "a comment on a live page points at the page; one on the whole artifact is made in the Clax view",
        ));
    }
    anchor.route = pu.route.clone();
    let snapshot = f
        .snapshot
        .ok_or_else(|| ApiError::bad_request("invalid_args", "field 'snapshot' is required"))?;
    let pending = f
        .pending
        .ok_or_else(|| ApiError::bad_request("invalid_args", "field 'pending' is required"))?;
    let title = clean_title(f.title.as_deref().unwrap_or(""), &pu.key.page_url());
    let clip_error = f.clip.as_deref().and_then(clip_problem);
    let clip = if clip_error.is_some() { None } else { f.clip };
    let body = f.body.unwrap_or_default();
    let mention = mentions_agent(&body);
    let pick = f.pick_id;
    let with_path = d.holds_token();
    let ctx = s.feedback_ctx();
    let events = s.events.clone();
    let live_ids = s.live_ids.clone();
    let key = pu.key;
    // The page, when it exists, is held for the request
    // (`clax_http::thread_host::MovingThreads::hold`): a move of its
    // threads waits for it, and one that happened sends the request to
    // their own store.
    let (resolved, found) = {
        let live_ids = live_ids.clone();
        let key = key.clone();
        s.store_call(move |st| {
            touch(&live_ids, st, &key.origin);
            let resolved = st.resolve_live_key(&key)?;
            let found = st.find_live_page(&resolved.key)?;
            Ok((resolved, found))
        })
        .await?
    };
    let hold = match found {
        Some(p) => Some(hold_page(&s, ArtifactId::parse(&p.artifact_id)?).await?),
        None => None,
    };
    if let (Some(pick), Some((id, Held::There, _))) = (&pick, &hold)
        && let Some(made) = held::live_picked(&s, id, pick, with_path).await?
    {
        let a = held_answer(&s, id, made, resolved.rule.clone()).await?;
        return Ok(live_answer(&s, a, clip_error));
    }
    let here = !matches!(&hold, Some((_, Held::There, _)));
    // Addresses pending at the page's own store, once its threads moved.
    let held_pend = match &hold {
        Some((id, Held::There, _)) => held_pending(&s, id, &pending).await?,
        _ => Vec::new(),
    };
    let r = resolved.clone();
    let path = key.path.clone();
    let audit_a = audit.clone();
    let replayed = pick.clone();
    let page = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let rule = r.rule.as_ref();
            let key = r.key.clone();
            if here
                && let Some(pick) = &replayed
                && let Some(a) = replay(st, &ctx, &key, pick, with_path, rule)?
            {
                return Ok(Err(a));
            }
            // A snapshot of this path settles only addresses of threads
            // made at it (a merged page holds others).
            let pending = st.pending_at_path(&pending, &key.origin, &path)?;
            let held: Vec<String> = held_pend
                .into_iter()
                .filter(|t| pending.contains(t))
                .collect();
            let e = live_ids
                .ensure_page(st, &audit_a, &key, &title, Some(&snapshot), &pending, &held)
                .await?;
            if e.new_version {
                events.publish(Event::Version {
                    artifact_id: e.artifact.id.clone(),
                    n: e.version.n,
                    by_page: false,
                    title: Some(e.artifact.title.clone()),
                    at: Some(e.version.created_at.clone()),
                });
            }
            // A linked thread this store holds is announced now; one its
            // page's own store holds, once the links reach it.
            let mut elsewhere = Vec::new();
            for tid in &e.linked {
                match st.get_thread(tid)? {
                    Some(t) => publish_thread(&ctx, st, &t),
                    None => elsewhere.push(tid.clone()),
                }
            }
            let author = author(st, &who)?;
            Ok(Ok((e, elsewhere, author)))
        })
        .await?;
    let (e, elsewhere, (author_name, author_public_id)) = match page {
        Ok(p) => p,
        Err(a) => return Ok(live_answer(&s, a, clip_error)),
    };
    let id = ArtifactId::parse(&e.artifact.id)?;
    // A page made by this request is held once it exists.
    let (held_at, _guard) = match hold {
        Some((held, at, guard)) if held == id => (at, guard),
        _ => {
            let (_, at, guard) = hold_page(&s, id.clone()).await?;
            (at, guard)
        }
    };
    let t = NewThread {
        author_public_id,
        version_n: e.version.n,
        anchor,
        author_name,
        body,
        clip,
        via_page: false,
    };
    if held_at == Held::There {
        held::publish_moved(&s, &id, elsewhere).await;
        let made = held::live_create(
            &s,
            audit,
            &id,
            t,
            pick,
            resolved.live_path.clone(),
            with_path,
        )
        .await?;
        let a = held_answer(&s, &id, made, resolved.rule.clone()).await?;
        return Ok(live_answer(&s, a, clip_error));
    }
    let ctx = s.feedback_ctx();
    let a = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let rule = resolved.rule.as_ref();
            let key = resolved.key.clone();
            let made = st
                .create_live_thread_async(
                    &audit,
                    &id,
                    t,
                    pick.as_deref(),
                    resolved.live_path.as_deref(),
                )
                .await?;
            let thread = match (made, &pick) {
                (Some(thread), _) => thread,
                (None, Some(pick)) => {
                    return replay(st, &ctx, &key, pick, with_path, rule)?
                        .ok_or(CoreError::NotFound);
                }
                (None, None) => return Err(CoreError::NotFound),
            };
            let named = thread
                .comments
                .first()
                .map(|c| c.body.clone())
                .unwrap_or_default();
            let (thread, unresolved) =
                announce_new_thread(st, &ctx, &audit, thread, mention, Some(&named), true)?;
            let view = thread_view(st, &thread, ctx.codex_push(), with_path)?;
            let page = st.live_page_of(&id)?.ok_or(CoreError::NotFound)?;
            Ok(Answer {
                made: true,
                view,
                page,
                artifact: e.artifact,
                version: e.version.n,
                rule: resolved.rule.clone(),
                unresolved,
            })
        })
        .await?;
    Ok(live_answer(&s, a, clip_error))
}

/// Holds live page `id`'s threads for a request
/// ([`clax_http::thread_host::MovingThreads::hold`]).
async fn hold_page(
    s: &AppState,
    id: ArtifactId,
) -> Result<(ArtifactId, Held, clax_http::thread_host::Guard), ApiError> {
    let (held, guard) = clax_rt::sendable(s.threads.hold(&id)).await?;
    Ok((id, held, guard))
}

/// The [`Answer`] of a thread on live page `id` whose threads their own
/// store holds ([`held::live_create`], [`held::live_picked`]).
async fn held_answer(
    s: &AppState,
    id: &ArtifactId,
    made: held::LiveMade,
    rule: Option<LiveRule>,
) -> Result<Answer, ApiError> {
    let (made, view, version, unresolved) = made;
    let aid = id.clone();
    let (page, artifact) = s
        .store_call(move |st| {
            Ok((
                st.live_page_of(&aid)?.ok_or(CoreError::NotFound)?,
                st.get_artifact(&aid)?.ok_or(CoreError::NotFound)?,
            ))
        })
        .await?;
    Ok(Answer {
        made,
        view,
        page,
        artifact,
        version,
        rule,
        unresolved,
    })
}

/// `POST /api/live/threads`'s answer of `a`: `201` with the thread made,
/// `clip_error` and `unresolved_mentions`; `200` with the thread a repeated
/// pick made before.
fn live_answer(s: &AppState, a: Answer, clip_error: Option<String>) -> (StatusCode, Json<Value>) {
    let mut out = json!({
        "thread": a.view,
        "page": page_view(s, &a.page, &a.artifact, a.rule.as_ref()),
        "version": a.version,
    });
    if !a.made {
        return (StatusCode::OK, Json(out));
    }
    if let Some(e) = clip_error {
        out["clip_error"] = json!(e);
    }
    if !a.unresolved.is_empty() {
        out["unresolved_mentions"] = json!(a.unresolved);
    }
    (StatusCode::CREATED, Json(out))
}

/// The fields of a `POST /api/live/snapshots`.
struct SnapshotFields {
    url: String,
    title: Option<String>,
    pending: Vec<String>,
    snapshot: Vec<u8>,
}

/// Reads a `POST /api/live/snapshots`: `url`, `pending` (a JSON array of
/// thread IDs) and `snapshot` are required, `title` is optional; any other
/// field, or one given twice, is 400 `invalid_args`.
async fn read_snapshot_fields(mut mp: Multipart) -> Result<SnapshotFields, ApiError> {
    let (mut url, mut title, mut pending, mut snapshot) = (None, None, None, None);
    while let Some(field) = mp
        .next_field()
        .await
        .map_err(|e| multipart_error(e.status(), e.body_text()))?
    {
        let name = field.name().unwrap_or("").to_string();
        if !matches!(name.as_str(), "url" | "title" | "pending" | "snapshot") {
            return Err(ApiError::bad_request(
                "invalid_args",
                format!(
                    "unknown field '{name}': a snapshot takes url, title, pending and snapshot"
                ),
            ));
        }
        let bytes = field
            .bytes()
            .await
            .map_err(|e| multipart_error(e.status(), e.body_text()))?;
        if name == "snapshot" && bytes.len() > MAX_SNAPSHOT {
            return Err(ApiError::bad_request(
                "snapshot_too_large",
                "a snapshot is at most 8 MiB",
            ));
        }
        let text = || {
            String::from_utf8(bytes.to_vec()).map_err(|_| {
                ApiError::bad_request("invalid_args", format!("field '{name}' is not UTF-8"))
            })
        };
        let twice = match name.as_str() {
            "url" => url.replace(text()?).is_some(),
            "title" => title.replace(text()?).is_some(),
            "pending" => pending.replace(parse_pending(&text()?)?).is_some(),
            _ => snapshot.replace(bytes.to_vec()).is_some(),
        };
        if twice {
            return Err(ApiError::bad_request(
                "invalid_args",
                format!("field '{name}' is given twice"),
            ));
        }
    }
    let required =
        |f: &str| ApiError::bad_request("invalid_args", format!("field '{f}' is required"));
    Ok(SnapshotFields {
        url: url.ok_or_else(|| required("url"))?,
        title,
        pending: pending.ok_or_else(|| required("pending"))?,
        snapshot: snapshot.ok_or_else(|| required("snapshot"))?,
    })
}

/// `POST /api/live/snapshots` (multipart `url`, `title`, `pending`,
/// `snapshot`): the extension's snapshot of a page with pending addresses
/// (spec L11). `pending` names the threads the extension saw pending when it
/// serialized the page; of those, the ones still pending on the page are
/// linked to the snapshot, stored as a new version even when identical to
/// the current one, and any other pending address waits for a later
/// snapshot. The check, the version and the links are one transaction.
/// Answers `{page, version, linked}` (the linked thread IDs, oldest address
/// first); 409 `nothing_pending`, writing nothing, when none of `pending` is
/// pending or the page does not exist; this route never creates a page.
pub async fn snapshot(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    audit: AuditCtx,
    mp: Result<Multipart, MultipartRejection>,
) -> Result<Json<Value>, ApiError> {
    let mp = mp.map_err(|e| multipart_error(e.status(), e.body_text()))?;
    let f = read_snapshot_fields(mp).await?;
    let pu = page_url(&f.url)?;
    let title = clean_title(f.title.as_deref().unwrap_or(""), &pu.key.page_url());
    let ctx = s.feedback_ctx();
    let events = s.events.clone();
    let key = pu.key;
    let path = key.path.clone();
    let (resolved, found) = s
        .store_call(move |st| {
            let resolved = st.resolve_live_key(&key)?;
            let found = st.find_live_page(&resolved.key)?;
            Ok((resolved, found))
        })
        .await?;
    // The page is held for the request: once its threads moved, the
    // addresses it settles are read pending at its own store.
    let hold = match &found {
        Some(p) => Some(hold_page(&s, ArtifactId::parse(&p.artifact_id)?).await?),
        None => None,
    };
    let held_pend = match &hold {
        Some((id, Held::There, _)) => held_pending(&s, id, &f.pending).await?,
        _ => Vec::new(),
    };
    let done = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let Some(p) = found else {
                return Ok(None);
            };
            let id = ArtifactId::parse(&p.artifact_id)?;
            // Only addresses of threads made at this path (see `thread`).
            let pending = st.pending_at_path(&f.pending, &p.origin, &path)?;
            let held: Vec<String> = held_pend
                .into_iter()
                .filter(|t| pending.contains(t))
                .collect();
            let Some((v, linked)) = st
                .snapshot_pending_async(&audit, &id, &title, &f.snapshot, &pending, &held)
                .await?
            else {
                return Ok(None);
            };
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            events.publish(Event::Version {
                artifact_id: a.id.clone(),
                n: v.n,
                by_page: false,
                title: Some(a.title.clone()),
                at: Some(v.created_at.clone()),
            });
            // Its page's own store's threads are announced once the links
            // reach it.
            let mut elsewhere = Vec::new();
            for tid in &linked {
                match st.get_thread(tid)? {
                    Some(t) => publish_thread(&ctx, st, &t),
                    None => elsewhere.push(tid.clone()),
                }
            }
            Ok(Some((p, a, v.n, linked, resolved.rule, elsewhere)))
        })
        .await?;
    let Some((page, artifact, n, linked, rule, elsewhere)) = done else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "nothing_pending",
            "none of the named threads has an address waiting for a snapshot",
        ));
    };
    if let Ok(id) = ArtifactId::parse(&page.artifact_id) {
        held::publish_moved(&s, &id, elsewhere).await;
    }
    drop(hold);
    Ok(Json(json!({
        "page": page_view(&s, &page, &artifact, rule.as_ref()),
        "version": n,
        "linked": linked,
    })))
}

/// Of `pending`, the threads of live page `id`, whose threads their own
/// store holds, that have an agent's address pending there, read there.
///
/// # Errors
/// The host's.
async fn held_pending(
    s: &AppState,
    id: &ArtifactId,
    pending: &[String],
) -> Result<Vec<String>, ApiError> {
    let mut out = Vec::new();
    for tid in pending {
        match held::held_one(s, id, tid).await {
            Ok((_, side)) if side.addressed_pending.is_some() => out.push(tid.clone()),
            Ok(_) => {}
            Err(e) if e.status == StatusCode::NOT_FOUND => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// The owner, by the token or the Clax extension: who may move threads,
/// change merge rules, and join or split sites. Refuses anyone else with 403 `forbidden` during
/// extraction, so the extractors after it (the audit context, which may
/// write a viewer row) never run for a refused request.
pub struct OwnerWrite(pub(crate) Identity);

impl axum::extract::FromRequestParts<AppState> for OwnerWrite {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let who = Identity::from_parts(&parts.headers, &parts.extensions, &state.token);
        if who.token || who.browser == clax_http::identity::Browser::Extension {
            Ok(OwnerWrite(who))
        } else {
            Err(ApiError::forbidden(
                "forbidden",
                "only the owner (the token or the Clax extension) moves threads and changes rules",
            ))
        }
    }
}

/// 403 `forbidden` unless the request holds an owner credential.
pub(crate) fn owner_reads(who: &Identity) -> Result<(), ApiError> {
    if who.is_owner() {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "forbidden",
            "only the owner lists a site's threads and rules",
        ))
    }
}

/// The origin a `site` or `rules` request names: the origin of `raw`, a
/// page URL or an origin ([`page_url`]).
pub(crate) fn origin_of(raw: &str) -> Result<String, ApiError> {
    Ok(page_url(raw)?.key.origin)
}

#[derive(Deserialize)]
pub struct SiteQuery {
    origin: String,
}

/// A thread view's last activity: its newest comment, creation or resolve.
fn last_activity(t: &Value) -> String {
    let mut at = [&t["created_at"], &t["resolved_at"]]
        .into_iter()
        .filter_map(Value::as_str)
        .max()
        .unwrap_or("")
        .to_string();
    for c in t["comments"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if let Some(c) = c["created_at"].as_str()
            && c > at.as_str()
        {
            at = c.to_string();
        }
    }
    at
}

/// The status a site summary counts a thread view under: `resolved`,
/// `addressed` (open, and an agent addressed it: a version or a pending
/// address), or `open`.
fn summary_status(t: &Value) -> &'static str {
    if t["status"] == "resolved" {
        "resolved"
    } else if t["addressed_in"].as_array().is_some_and(|a| !a.is_empty())
        || !t["addressed_pending"].is_null()
    {
        "addressed"
    } else {
        "open"
    }
}

/// `GET /api/live/site?origin=<origin or page URL>` (the owner): every live
/// page of the origin's site (spec §7.2: of every origin joined to it) that
/// has threads, newest activity first, as `{origin, site, rules, pages:
/// [{page, summary: {open, addressed, resolved, last_activity}, threads}]}`.
/// `site` is the origin's site ([`super::sites::site_view`]) with `joining`:
/// how many threads a join not finished has still to re-file; their pages
/// are listed too, their page views marked `pending: true`. `page` is [`page_view`]; `threads` are
/// thread views (resolved ones too), newest activity first; `rules` the
/// origin's merge rules ([`rule_view`]), oldest first.
pub async fn site(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    who: Identity,
    q: Result<Query<SiteQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    // Thread views serve people (spec §7.5): an agent reads a live
    // page's threads through the filtered routes.
    d.refuse_agents()?;
    owner_reads(&who)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let origin = origin_of(&q.origin)?;
    let with_path = d.holds_token();
    let codex = s.feedback_ctx().codex_push();
    let o = origin.clone();
    let (pages, rules, joined) = s
        .store_call(move |st| {
            let joined = st.joined_site(&o)?;
            let pages = st.site_pages(&o)?;
            let all: Vec<_> = pages.iter().flat_map(|p| p.threads.clone()).collect();
            let mut views = thread_views(st, &all, codex, with_path)?.into_iter();
            let mut out = Vec::new();
            for p in pages {
                let threads: Vec<Value> = views.by_ref().take(p.threads.len()).collect();
                out.push((p.page, p.title, p.current_version, threads, p.pending));
            }
            Ok((out, st.live_rules(&o)?, joined))
        })
        .await?;
    let mut groups: Vec<(String, Value)> = pages
        .into_iter()
        .filter(|(_, _, _, threads, _)| !threads.is_empty())
        .map(|(page, title, current, mut threads, pending)| {
            threads.sort_by_cached_key(|t| std::cmp::Reverse(last_activity(t)));
            let count = |st: &str| threads.iter().filter(|t| summary_status(t) == st).count();
            let last = threads.first().map(last_activity).unwrap_or_default();
            let rule = rules.iter().find(|r| r.pattern == page.path);
            let mut view = page_json(&s, &page, &title, current, rule);
            if pending {
                view["pending"] = json!(true);
            }
            let group = json!({
                "page": view,
                "summary": {
                    "open": count("open"),
                    "addressed": count("addressed"),
                    "resolved": count("resolved"),
                    "last_activity": last,
                },
                "threads": threads,
            });
            (last, group)
        })
        .collect();
    groups.sort_by(|a, b| b.0.cmp(&a.0));
    let mut site = super::sites::site_view(&joined);
    site["joining"] = json!(pages_pending_threads(&groups));
    Ok(Json(json!({
        "origin": origin,
        "site": site,
        "rules": rules.iter().map(rule_view).collect::<Vec<_>>(),
        "pages": groups.into_iter().map(|(_, g)| g).collect::<Vec<_>>(),
    })))
}

/// How many threads of the listing's pending pages (spec §7.2: a join not
/// finished) are still to be re-filed.
fn pages_pending_threads(groups: &[(String, Value)]) -> usize {
    groups
        .iter()
        .filter(|(_, g)| g["page"]["pending"] == true)
        .map(|(_, g)| g["threads"].as_array().map_or(0, Vec::len))
        .sum()
}

/// What a re-filing route needs besides the store: `audit` is the
/// request's, under which the re-filing's changes are recorded.
/// `crossing` keeps, as `(new page, thread)`, each re-filed thread whose
/// rows cross between two stores ([`clax_store::thread_transfer`]): it is
/// announced once carried ([`RefileCtx::announce_carried`]).
#[derive(Clone)]
pub(crate) struct RefileCtx {
    pub(crate) feedback: clax_realtime::feedback::FeedbackCtx,
    pub(crate) live_ids: std::sync::Arc<clax_realtime::live::LiveIds>,
    cache: std::sync::Arc<clax_http::wrap_cache::WrapCache>,
    pub(crate) audit: AuditCtx,
    crossing: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
}

impl RefileCtx {
    pub(crate) fn of(s: &AppState, audit: AuditCtx) -> RefileCtx {
        RefileCtx {
            feedback: s.feedback_ctx(),
            live_ids: s.live_ids.clone(),
            cache: s.wrap_cache.clone(),
            audit,
            crossing: Default::default(),
        }
    }

    /// Announces each re-filed thread that crossed between two stores,
    /// once the route carried the transfers ([`carry_transfers`]): its view
    /// on its new page, read where it landed, the instance or that page's
    /// own store. One still crossing (a transfer the host's pass resumes)
    /// is not announced.
    pub(crate) async fn announce_carried(&self, s: &AppState) {
        let due = std::mem::take(&mut *self.crossing.lock().unwrap_or_else(|e| e.into_inner()));
        if due.is_empty() {
            return;
        }
        let ctx = self.feedback.clone();
        let there = s
            .store_call(move |st| {
                let mut there = Vec::new();
                for (to, tid) in due {
                    match landed(st, &to, &tid)? {
                        Landed::Here(t) => publish_thread(&ctx, st, &t),
                        Landed::There => there.push((to, tid)),
                        Landed::Crossing => {}
                    }
                }
                Ok(there)
            })
            .await;
        let there = match there {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(error = %e.message, "re-filed threads' changes were not announced");
                return;
            }
        };
        for (to, tid) in there {
            if let Ok(id) = ArtifactId::parse(&to) {
                held::publish_moved(s, &id, vec![tid]).await;
            }
        }
    }

    /// [`Store::refile_threads`], announcing what it did; when it fails, the
    /// pages of `fresh` (made for it) that hold no thread are deleted again.
    pub(crate) async fn refile(
        &self,
        st: &Store,
        moves: &[(String, Refile)],
        how: &MoveBy,
        fresh: &[String],
    ) -> clax_core::Result<Refiled> {
        match st
            .refile_threads_async(&self.audit, moves, how, fresh)
            .await
        {
            Ok(done) => {
                announce_refiled(st, &self.feedback, &done, &self.crossing)?;
                Ok(done)
            }
            Err(e) => {
                for aid in fresh {
                    if let Err(e) = self.discard_if_empty(st, aid).await {
                        tracing::warn!(error = %e, artifact_id = aid.as_str(), "could not delete an empty live page");
                    }
                }
                Err(e)
            }
        }
    }

    pub(crate) async fn discard_if_empty(&self, st: &Store, aid: &str) -> clax_core::Result<()> {
        let id = ArtifactId::parse(aid)?;
        if st.has_threads(&id)? || st.threads_crossing_to(&id)? {
            return Ok(());
        }
        st.delete_artifact_async(&self.audit, &id).await?;
        self.cache.remove_artifact(aid);
        self.feedback.events.publish(Event::ArtifactDeleted {
            artifact_id: aid.to_string(),
        });
        self.live_ids.remove(aid);
        Ok(())
    }
}

/// The pages threads `tids` are on (by their rows or their summaries), for
/// a re-filing to hold ([`hold_pages`]).
fn pages_of_threads<'a>(
    st: &Store,
    tids: impl Iterator<Item = &'a str>,
) -> clax_core::Result<Vec<String>> {
    let mut pages = Vec::new();
    for tid in tids {
        pages.extend(st.artifact_of_thread(tid)?.map(|a| a.as_str().to_string()));
    }
    Ok(pages)
}

/// Holds pages `ids` for a re-filing
/// ([`clax_http::thread_host::MovingThreads::hold`]), each once, in ID
/// order as [`clax_http::thread_host::MovingThreads::carry`] takes its
/// two: no move of any of them runs while the re-filing writes, and a move
/// of one that stopped part-way is finished first, so the re-filing never
/// meets a move's fence. The guards are dropped before the transfers are
/// carried ([`carry_transfers`]), which takes the pages alone.
async fn hold_pages(
    s: &AppState,
    mut ids: Vec<String>,
) -> Result<Vec<clax_http::thread_host::Guard>, ApiError> {
    ids.sort();
    ids.dedup();
    let mut held = Vec::with_capacity(ids.len());
    for id in ids {
        let aid = ArtifactId::parse(&id)?;
        held.push(clax_rt::sendable(s.threads.hold(&aid)).await?.1);
    }
    Ok(held)
}

/// Carries the transfers of re-filed threads between two pages' stores
/// ([`clax_http::thread_host::MovingThreads::carry_transfers`]): before a
/// re-filing, so none of its threads is still crossing, and after it, so
/// the threads it re-filed are on their new page's store when the answer
/// goes. A transfer that fails is logged and left for the host's pass,
/// which resumes it.
pub(crate) async fn carry_transfers(s: &AppState) {
    if let Err(e) = clax_rt::sendable(s.threads.carry_transfers()).await {
        tracing::warn!(error = %e, "a re-filed thread did not cross to its new page's store yet");
    }
}

/// Where re-filed thread `tid`, re-filed onto page `to`, is once its
/// transfer is carried ([`clax_store::thread_transfer`]).
pub(crate) enum Landed {
    /// At the instance, on `to`.
    Here(Box<clax_core::model::Thread>),
    /// At `to`'s own store, where `to`'s threads moved.
    There,
    /// On neither yet: its transfer is still to carry.
    Crossing,
}

/// [`Landed`] of thread `tid` re-filed onto page `to`, read at `st`.
///
/// # Errors
/// The store's.
pub(crate) fn landed(st: &Store, to: &str, tid: &str) -> clax_core::Result<Landed> {
    if st.thread_transfer(tid)?.is_some() {
        return Ok(Landed::Crossing);
    }
    if let Some(t) = st.get_thread(tid)? {
        return Ok(match t.artifact_id == to {
            true => Landed::Here(Box::new(t)),
            false => Landed::Crossing,
        });
    }
    Ok(
        match st.thread_is_summarised(tid)?
            && st.facts_thread(tid)?.is_some_and(|t| t.artifact_id == to)
        {
            true => Landed::There,
            false => Landed::Crossing,
        },
    )
}

/// Publishes what a re-filing did: each version written, then for each
/// thread that changed page `thread_moved` on the page it left (and, for
/// clients that know only it, `thread_deleted` on that page's own topics),
/// and each re-filed thread's view on its page: now for one the instance
/// holds and holds still, else (`crossing`, as `(new page, thread)`) once
/// its rows crossed ([`RefileCtx::announce_carried`]).
fn announce_refiled(
    st: &Store,
    ctx: &clax_realtime::feedback::FeedbackCtx,
    done: &Refiled,
    crossing: &std::sync::Mutex<Vec<(String, String)>>,
) -> clax_core::Result<()> {
    let mut titles: HashMap<String, String> = HashMap::new();
    for v in &done.versions {
        if !titles.contains_key(&v.artifact_id) {
            let a = st
                .get_artifact(&ArtifactId::parse(&v.artifact_id)?)?
                .ok_or(CoreError::NotFound)?;
            titles.insert(v.artifact_id.clone(), a.title);
        }
        ctx.events.publish(Event::Version {
            artifact_id: v.artifact_id.clone(),
            n: v.n,
            by_page: false,
            title: titles.get(&v.artifact_id).cloned(),
            at: Some(v.created_at.clone()),
        });
    }
    for m in &done.moved {
        if m.from != m.to {
            ctx.events.publish(Event::ThreadMoved {
                artifact_id: m.from.clone(),
                thread_id: m.thread_id.clone(),
                to_artifact_id: m.to.clone(),
            });
            ctx.events.publish(Event::ThreadDeleted {
                artifact_id: m.from.clone(),
                thread_id: m.thread_id.clone(),
                moved: true,
            });
        }
        match st.get_thread(&m.thread_id)? {
            Some(t) if st.thread_transfer(&m.thread_id)?.is_none() => {
                publish_thread(ctx, st, &t);
            }
            _ => crossing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((m.to.clone(), m.thread_id.clone())),
        }
    }
    Ok(())
}

/// Finds or makes the live page `key` (titled `title` when made) and
/// announces a version it wrote; `fresh` when this call made it.
pub(crate) async fn target_page(
    st: &Store,
    audit: &AuditCtx,
    live_ids: &clax_realtime::live::LiveIds,
    events: &clax_core::EventBus,
    key: &PageKey,
    title: &str,
) -> clax_core::Result<(String, bool)> {
    let e = live_ids
        .ensure_page(st, audit, key, title, None, &[], &[])
        .await?;
    if e.new_version {
        events.publish(Event::Version {
            artifact_id: e.artifact.id.clone(),
            n: e.version.n,
            by_page: false,
            title: Some(e.artifact.title.clone()),
            at: Some(e.version.created_at.clone()),
        });
    }
    Ok((e.artifact.id, e.created))
}

/// The owner's view of thread `tid` re-filed onto page `to`, read where it
/// landed ([`landed`]).
///
/// # Errors
/// 503 `threads_elsewhere` for a thread still crossing; the store's and
/// the host's.
async fn landed_view(
    s: &AppState,
    to: &str,
    tid: &str,
    with_path: bool,
) -> Result<Value, ApiError> {
    let codex = s.feedback_ctx().codex_push();
    let (t2, tid2) = (to.to_string(), tid.to_string());
    let here = s
        .store_call(move |st| {
            Ok(match landed(st, &t2, &tid2)? {
                Landed::Here(t) => Some(Some(thread_view(st, &t, codex, with_path)?)),
                Landed::There => Some(None),
                Landed::Crossing => None,
            })
        })
        .await?;
    match here {
        Some(Some(view)) => Ok(view),
        Some(None) => {
            let id = ArtifactId::parse(to)?;
            let (t, side) = held::held_one(s, &id, tid).await?;
            Ok(s.store_call(move |st| {
                clax_http::views::thread::thread_view_held(st, &t, &side, codex, with_path)
            })
            .await?)
        }
        None => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "threads_elsewhere",
            "the thread is re-filed and still crossing to its new page's store: read it again",
        )),
    }
}

/// `viewer:<public ID>` of the owner, who moves threads.
pub(crate) fn mover(st: &Store, who: &Identity) -> clax_core::Result<String> {
    let v = who.ensure_viewer(st)?.ok_or(CoreError::NotFound)?;
    Ok(format!("viewer:{}", v.public_id))
}

/// The live page `id` with its artifact, for an answer.
pub(crate) fn page_of(st: &Store, id: &str) -> clax_core::Result<(LivePage, Artifact)> {
    let id = ArtifactId::parse(id)?;
    Ok((
        st.live_page_of(&id)?.ok_or(CoreError::NotFound)?,
        st.get_artifact(&id)?.ok_or(CoreError::NotFound)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveBody {
    page_url: String,
}

/// `POST /api/live/threads/<tid>/move` `{page_url}` (the owner: the token
/// or the extension): re-files the live page's thread `tid` under the live
/// page `page_url` names (its merge rule's canonical page when one maps it;
/// made when missing), at `page_url`'s route, keeping its comments, history,
/// clip, snapshot links and agents (spec 2026-10-05-chrome-overlay-design
/// §7.1). Answers `{thread, page, moved}`; `moved` is false, and nothing is
/// written, when the thread is already there. 400 `cross_origin` for a page
/// of another site (an origin not joined to the thread's: nothing written); 404 for a missing thread or one not
/// on a live page. A thread of a page whose threads moved to a store of
/// their own is re-filed as one here is, its rows crossing between the two
/// stores ([`clax_store::thread_transfer`]), and answered as it is where
/// it landed; 503 `threads_elsewhere` while it is still crossing.
pub async fn move_thread(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    OwnerWrite(who): OwnerWrite,
    audit: AuditCtx,
    p: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
    body: Result<Json<MoveBody>, axum::extract::rejection::JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    // Thread views serve people (spec §7.5): an agent reads a live
    // page's threads through the filtered routes.
    d.refuse_agents()?;
    let tid = super::artifacts::path(p)?;
    let b = super::artifacts::body(body)?;
    let pu = page_url(&b.page_url)?;
    carry_transfers(&s).await;
    let rc = RefileCtx::of(&s, audit);
    let carried = rc.clone();
    let with_path = who.token;
    let thread_id = tid.clone();
    let (to, page, artifact, rule, moved) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            // Its page: from its summary once that page's threads moved.
            let t = st.facts_thread(&tid)?.ok_or(CoreError::NotFound)?;
            let Some(origin) = rc.live_ids.origin_of(&t.artifact_id) else {
                return Err(CoreError::NotFound);
            };
            // Within its site, joined origins included (spec §7.2).
            if rc.live_ids.site_key(&origin) != rc.live_ids.site_key(&pu.key.origin) {
                return Err(CoreError::invalid(
                    "cross_origin",
                    "a thread moves only to a page of its own site",
                ));
            }
            let r = st.resolve_live_key(&pu.key)?;
            let title = clean_title("", &pu.key.page_url());
            let (to, made) = target_page(
                st,
                &rc.audit,
                &rc.live_ids,
                &rc.feedback.events,
                &r.key,
                &title,
            )
            .await?;
            let refile = Refile {
                thread_id: tid.clone(),
                live_path: r.live_path,
                route: pu.route,
            };
            let how = MoveBy {
                by: mover(st, &who)?,
                kind: KIND_MOVE,
                rule_id: None,
            };
            let fresh: Vec<String> = made.then(|| to.clone()).into_iter().collect();
            let done = rc.refile(st, &[(to.clone(), refile)], &how, &fresh).await?;
            let (page, artifact) = page_of(st, &to)?;
            Ok((to, page, artifact, r.rule, !done.moved.is_empty()))
        })
        .await?;
    carry_transfers(&s).await;
    carried.announce_carried(&s).await;
    let view = landed_view(&s, &to, &thread_id, with_path).await?;
    Ok(Json(json!({
        "thread": view,
        "page": page_view(&s, &page, &artifact, rule.as_ref()),
        "moved": moved,
    })))
}

/// `GET /api/live/rules?origin=<origin or page URL>` (the owner):
/// `{origin, rules}`, the origin's merge rules in force ([`rule_view`]),
/// oldest first.
pub async fn rules(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    who: Identity,
    q: Result<Query<SiteQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    owner_reads(&who)?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let origin = origin_of(&q.origin)?;
    let o = origin.clone();
    let rules = s.store_call(move |st| st.live_rules(&o)).await?;
    Ok(Json(json!({
        "origin": origin,
        "rules": rules.iter().map(rule_view).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleBody {
    origin: String,
    pattern: String,
}

/// `POST /api/live/rules` `{origin, pattern}` (the owner: the token or the
/// extension): adds a merge rule (spec 2026-10-05-chrome-overlay-design
/// §7.1) and applies it: the live pages of `origin` whose path `pattern`
/// matches are one page from now on, the canonical page whose path is
/// `pattern`, and the threads of the origin whose path the rule now wins
/// are re-filed there (made when missing), as a move would, at most
/// [`MAX_REFILE`] a request, all of them in one transaction, with the
/// pages they leave and the rule's page held ([`hold_pages`]). Answers `201
/// {rule, page, moved, remaining}` (`page`: the canonical page, or null
/// when it does not exist; `moved`: the re-filed thread IDs; `remaining`:
/// threads left for the next request); `200` for a rule the origin already
/// has, applied again (to the remaining threads). 400 `invalid_pattern`,
/// `too_many_rules`.
pub async fn add_rule(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    OwnerWrite(who): OwnerWrite,
    audit: AuditCtx,
    body: Result<Json<RuleBody>, axum::extract::rejection::JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let b = super::artifacts::body(body)?;
    let pattern = PathPattern::parse(&b.pattern)?;
    let origin = origin_of(&b.origin)?;
    let canonical = page_url(&format!("{origin}{}", pattern.as_str()))?;
    if canonical.key.path != pattern.as_str() || canonical.route.is_some() {
        return Err(ApiError::bad_request(
            "invalid_pattern",
            "the pattern is not a path as the URL parser writes it",
        ));
    }
    carry_transfers(&s).await;
    let rc = RefileCtx::of(&s, audit);
    let carried = rc.clone();
    let (a, key) = (rc.audit.clone(), canonical.key.clone());
    let (rule, created, pages) = s
        .store_call(move |st| {
            let (rule, created) = st.add_live_rule(&a, &origin, &pattern)?;
            let (refiles, _) = st.merge_candidates(&rule, MAX_REFILE)?;
            let mut pages = pages_of_threads(st, refiles.iter().map(|r| r.thread_id.as_str()))?;
            pages.extend(st.find_live_page(&key)?.map(|p| p.artifact_id));
            Ok((rule, created, pages))
        })
        .await?;
    let held = hold_pages(&s, pages).await?;
    let r = rule.clone();
    let (page, moved, remaining) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let rule = r;
            let (refiles, remaining) = st.merge_candidates(&rule, MAX_REFILE)?;
            if refiles.is_empty() {
                let page = match st.find_live_page(&canonical.key)? {
                    Some(p) => Some(page_of(st, &p.artifact_id)?),
                    None => None,
                };
                return Ok((page, Vec::new(), remaining));
            }
            let title = clean_title("", &canonical.key.page_url());
            let (to, made) = target_page(
                st,
                &rc.audit,
                &rc.live_ids,
                &rc.feedback.events,
                &canonical.key,
                &title,
            )
            .await?;
            let how = MoveBy {
                by: mover(st, &who)?,
                kind: KIND_MERGE,
                rule_id: Some(rule.id.clone()),
            };
            let moves: Vec<(String, Refile)> =
                refiles.into_iter().map(|r| (to.clone(), r)).collect();
            let fresh: Vec<String> = made.then(|| to.clone()).into_iter().collect();
            let done = rc.refile(st, &moves, &how, &fresh).await?;
            let remaining = remaining + done.deferred;
            let moved = done.moved.into_iter().map(|m| m.thread_id).collect();
            Ok((Some(page_of(st, &to)?), moved, remaining))
        })
        .await?;
    drop(held);
    carry_transfers(&s).await;
    carried.announce_carried(&s).await;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(json!({
            "rule": rule_view(&rule),
            "page": page.map(|(p, a)| page_view(&s, &p, &a, Some(&rule))),
            "moved": moved,
            "remaining": remaining,
        })),
    ))
}

/// `DELETE /api/live/rules/<id>` (the owner: the token or the extension):
/// deletes a merge rule and un-merges (spec §7.1, owner ruling
/// 2026-10-06): the rule maps nothing from now on, and each thread it
/// merged that has not moved since goes back to the page of the path it
/// was made at (made when missing; another rule's canonical page when one
/// maps that path), at most [`MAX_REFILE`] a request, in one transaction,
/// with the rule's page and the pages they go to held ([`hold_pages`]).
/// Answers `{rule, moved, remaining}`; while `remaining` is above 0 the
/// rule is kept as `deleting` and the request is repeated; then it is gone
/// (404 after that).
pub async fn delete_rule(
    State(s): State<AppState>,
    _d: clax_http::agent::DeniedToGrants,
    _o: SameOrigin,
    OwnerWrite(who): OwnerWrite,
    audit: AuditCtx,
    p: Result<axum::extract::Path<String>, axum::extract::rejection::PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = super::artifacts::path(p)?;
    carry_transfers(&s).await;
    let rc = RefileCtx::of(&s, audit);
    let carried = rc.clone();
    let a = rc.audit.clone();
    let (rule, pages) = s
        .store_call(move |st| {
            let rule = st.mark_rule_deleted(&a, &id)?.ok_or(CoreError::NotFound)?;
            let (back, _) = st.unmerge_candidates(&rule, MAX_REFILE)?;
            let mut pages = pages_of_threads(st, back.iter().map(|(_, r)| r.thread_id.as_str()))?;
            for (key, _) in &back {
                pages.extend(st.find_live_page(key)?.map(|p| p.artifact_id));
            }
            Ok((rule, pages))
        })
        .await?;
    let held = hold_pages(&s, pages).await?;
    let (rule, moved, remaining, deleting) = s
        .store_call_async(move |st| async move {
            let st = &*st;
            let (back, remaining) = st.unmerge_candidates(&rule, MAX_REFILE)?;
            let mut moves = Vec::new();
            let mut fresh: Vec<String> = Vec::new();
            for (key, refile) in back {
                let title = clean_title("", &key.page_url());
                let made = target_page(
                    st,
                    &rc.audit,
                    &rc.live_ids,
                    &rc.feedback.events,
                    &key,
                    &title,
                )
                .await;
                let (to, made) = match made {
                    Ok(m) => m,
                    Err(e) => {
                        for aid in &fresh {
                            let _ = rc.discard_if_empty(st, aid).await;
                        }
                        return Err(e);
                    }
                };
                if made {
                    fresh.push(to.clone());
                }
                moves.push((to, refile));
            }
            let how = MoveBy {
                by: mover(st, &who)?,
                kind: KIND_UNMERGE,
                rule_id: Some(rule.id.clone()),
            };
            let done = rc.refile(st, &moves, &how, &fresh).await?;
            // Pages made for threads left for the next request stay only
            // once they hold one.
            for aid in &fresh {
                rc.discard_if_empty(st, aid).await?;
            }
            let remaining = remaining + done.deferred;
            let deleting = remaining > 0;
            if !deleting {
                // Not when a re-add put it back in force meanwhile.
                st.drop_rule(&rc.audit, &rule.id)?;
            }
            let moved: Vec<String> = done.moved.into_iter().map(|m| m.thread_id).collect();
            Ok((rule, moved, remaining, deleting))
        })
        .await?;
    drop(held);
    carry_transfers(&s).await;
    carried.announce_carried(&s).await;
    let mut rule = rule_view(&rule);
    rule["deleting"] = json!(deleting);
    Ok(Json(
        json!({"rule": rule, "moved": moved, "remaining": remaining}),
    ))
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn titles_lose_control_characters_and_are_cut() {
        assert_eq!(clean_title("  A\u{0}b\n\tc  ", "f"), "Ab c");
        assert_eq!(clean_title("\u{1b}\u{7f} ", "f"), "f");
        assert_eq!(
            clean_title(&"é".repeat(300), "f").chars().count(),
            MAX_TITLE
        );
        assert_eq!(clean_title("a\u{2028}b", "f"), "a b");
        assert_eq!(clean_title("a\u{200B}b\u{FEFF}\u{AD}\u{202E}c", "f"), "abc");
        assert_eq!(clean_title("\u{200B}\u{FEFF}", "f"), "f");
        let long = format!("https://example.com/{}", "p".repeat(250));
        assert_eq!(clean_title("", &long).chars().count(), MAX_TITLE);
        for t in ["a\u{200B}b", "", " \u{202E}"] {
            let title = clean_title(t, &long);
            clax_core::publish::check_meta_text(Some(&title), None, None).unwrap();
        }
    }
}
