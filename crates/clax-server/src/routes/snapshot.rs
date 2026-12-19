//! `GET /api/artifacts/<aid>/snapshot[?tab=<ID>]`: the spectator snapshot
//! (spec 2026-10-11-clax-dev-hosted-design §16.2). A person beyond the
//! artifact's live seats holds no live connection ([`clax_http::seats`]); their
//! page polls this every 5 s while visible instead.
//!
//! The answer is the artifact as any person reads it, with nothing of the
//! caller's own (no attention, no looked or seen marks of theirs, no session
//! IDs): `{artifact, versions, threads, presence, viewing, seats_free,
//! guest_seats_free, built_at}`, where `threads` lists every thread,
//! resolved ones included, `viewing` counts the people seated and the
//! spectators seen in the last 15 s, `seats_free` the people seats free for
//! a connected person and `guest_seats_free` those free for a guest, and
//! `built_at` is the daemon's time of the build in ms. Every caller gets
//! the same bytes, so a build is shared for 5 s per artifact and head
//! version: `x-clax-cache` says `hit` or `miss`, and a new version is a
//! miss at once.
//!
//! People only: agents are never spectators and read through the filtered
//! routes (403 `not_for_agents` for the owner's, 403 `forbidden` for a
//! person's). A hosted daemon's person whose rights do not read comments
//! there (`clax-comments` `read`, [`clax_http::hosted::reads_comments`]) gets
//! `threads` empty: the shared build, less its threads. 404 for a missing artifact or a live page the request may not
//! see. A caller without a seat is noted as viewing: a person or a named
//! guest by their seat key, anyone else by `tab` (an ID its page picks,
//! at most 32 letters, digits, `-` or `_`), counted per client address.

use super::artifacts::path;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use clax_core::CoreError;
use clax_http::error::ApiError;
use clax_http::headers::parse_id;
use clax_http::identity::Identity;
use clax_http::state::AppState;
use clax_http::views::artifact::live_part;
use clax_http::views::artifact::strip_sessions;
use clax_http::views::artifact::with_owner;
use clax_http::views::thread::VisFor;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct SnapshotQuery {
    tab: Option<String>,
}

/// Threads read per page while building.
const PAGE: usize = 200;

fn tab_ok(t: &str) -> bool {
    !t.is_empty()
        && t.len() <= 32
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub async fn snapshot(
    State(s): State<AppState>,
    d: clax_http::agent::DeniedToGrants,
    who: Identity,
    sees: clax_http::live_access::SeesLive,
    extensions: axum::http::Extensions,
    aid: Result<Path<String>, PathRejection>,
    q: Result<Query<SnapshotQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    d.refuse_agents()?;
    let id = parse_id(&path(aid)?)?;
    sees.check(&s.live_ids, id.as_str())?;
    let Query(q) = q.map_err(|e| ApiError::bad_request("invalid_query", e.body_text()))?;
    let lookup = id.clone();
    let member = extensions
        .get::<clax_http::hosted::HostedRequest>()
        .and_then(|h| h.member.clone());
    let (head, key, comments) = s
        .store_call(move |st| {
            let a = st.get_artifact(&lookup)?.ok_or(CoreError::NotFound)?;
            let key = who
                .caller(st, None)
                .ok()
                .and_then(|c| clax_http::seats::key_for(&c));
            let comments = clax_http::hosted::reads_comments(st, member.as_ref(), lookup.as_str())?;
            Ok((a.current_version, key, comments))
        })
        .await?;
    let spectator = key.or_else(|| {
        let client = clax_http::identity::peer_of(&extensions)
            .map_or_else(String::new, |p| p.ip().to_string());
        q.tab
            .as_deref()
            .filter(|t| tab_ok(t))
            .map(|t| format!("tab:{client}:{t}"))
    });
    // Where another server holds the artifact's seats and presence (a
    // clax's shell object on the Worker), it notes the spectator and
    // answers them; else this server's own, on a task of its own as the
    // host's calls are not `Send` on wasm32.
    let (host, ask, k) = (s.site_host.clone(), id.clone(), spectator.clone());
    let remote = clax_rt::spawn(async move { host.live_view(&ask, k).await })
        .await
        .ok()
        .flatten();
    let live = remote.unwrap_or_else(|| {
        clax_http::site_host::live_view_here(&s, id.as_str(), spectator.as_deref())
    });
    if let Some(body) = s.seats.shared_snapshot(id.as_str(), head) {
        return Ok(respond(body, "hit", comments));
    }
    // Requests that miss together share one build.
    let lock = s.seats.build_lock(id.as_str());
    let _building = lock.lock().await;
    if let Some(body) = s.seats.shared_snapshot(id.as_str(), head) {
        return Ok(respond(body, "hit", comments));
    }
    let working = s.working.for_artifact(id.as_str());
    let presence = live.presence.clone();
    let vf = VisFor::of(&clax_http::auth::Caller::Anonymous, &s);
    let codex = s.feedback_ctx().codex_push();
    let build = id.clone();
    let mut v = s
        .store_call(move |st| {
            let id = build;
            let a = st.get_artifact(&id)?.ok_or(CoreError::NotFound)?;
            let owner = match &a.owner_session_id {
                Some(sid) => st.get_session(sid)?,
                None => None,
            };
            let artifact = with_owner(
                &a,
                owner.as_ref(),
                &working,
                &st.participants(&id)?,
                live_part(st, &a)?.as_ref(),
            );
            let vis = vf.build(st)?;
            let mut threads = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let (ts, next) = st.list_threads(&id, true, cursor.as_deref(), PAGE)?;
                threads.extend(vis.filter_threads(st, &ts, codex, false)?);
                match next {
                    Some(c) => cursor = Some(c),
                    None => break,
                }
            }
            Ok(json!({
                "artifact": artifact,
                "versions": st.list_versions(&id)?,
                "threads": threads,
                "presence": presence,
            }))
        })
        .await?;
    strip_sessions(&mut v);
    let counts = live.counts;
    v["viewing"] = json!(counts.viewing);
    v["seats_free"] = json!(counts.seats_free);
    v["guest_seats_free"] = json!(counts.guest_seats_free);
    v["built_at"] = json!(s.seats.now_ms());
    let body = Arc::new(v.to_string().into_bytes());
    s.seats.keep_snapshot(id.as_str(), head, body.clone());
    Ok(respond(body, "miss", comments))
}

/// The shared build `body` as the answer; with `comments` false, less its
/// threads.
fn respond(body: Arc<Vec<u8>>, cache: &'static str, comments: bool) -> Response {
    let bytes = if comments {
        (*body).clone()
    } else {
        match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(mut v) => {
                v["threads"] = json!([]);
                v.to_string().into_bytes()
            }
            Err(_) => b"{}".to_vec(),
        }
    };
    let mut res = bytes.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("x-clax-cache", HeaderValue::from_static(cache));
    res
}
