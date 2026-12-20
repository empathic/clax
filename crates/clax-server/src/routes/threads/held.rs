//! The thread routes for an artifact whose threads a store of their own
//! holds (`clax_http::thread_host`, [`HeldThere`]): the request is decided
//! here as for threads in this server's store (who may write, as whom,
//! under which key, the agent session and its ownership of the thread),
//! and the write is made at the threads' own store by one typed call
//! ([`ThreadWrite`]); what it changed of this server's rows (audit
//! records, deliveries, approvals, summaries) comes back through that
//! store's outbox, which is applied before the request answers
//! ([`clax_http::thread_host::MovingThreads::after_write`]). The answer
//! renders the thread as it is there, with this server's own rows
//! ([`Vis::filter_held_threads`]), as a single store answers the same
//! request.
//!
//! What a person's comment sends to agents (a mention of `@agent` or of
//! an agent by name, a comment on a thread sent to one) is decided and
//! made at the instance, which holds the sessions and their deliveries,
//! when it applies the `comment.sends` operation the comment's write put
//! in its store's outbox (`clax_store::comment_sends`), once: at the
//! instance before the request answers, which then answers the thread as
//! sent and the `@name`s that reached no agent; at a clax's own server
//! (the shell object's), which holds no sessions, when the instance takes
//! the outbox it is told of, the answer reading the thread as its store
//! holds it and naming no unresolved `@name`.

use super::*;
use clax_http::thread_host::{HeldThere, ThreadHost};
use clax_http::views::thread::{Vis, thread_event_views_held};
use clax_store::thread_calls::{
    SessionSnapshot, ThreadCall, ThreadSide, ThreadWrite, ThreadWriteCall, WireKey, WriteDone,
};

/// The marker a held artifact's request carries.
pub(super) type There = Option<axum::Extension<HeldThere>>;

/// Thread `tid` of `id` as its own store holds it, read as this server
/// reads it ([`Store::take_held`]), with what its thread tables add.
///
/// # Errors
/// `NotFound` for a thread of another artifact; the host's.
pub(super) async fn held_one(
    s: &AppState,
    id: &ArtifactId,
    tid: &str,
) -> Result<(Thread, ThreadSide), ApiError> {
    let (mut ts, mut sides, _) = held_threads(
        s,
        id,
        ThreadCall::Get {
            thread_id: tid.to_string(),
        },
    )
    .await?;
    let t = ts.pop().ok_or(CoreError::NotFound)?;
    thread_checked(&t, id)?;
    Ok((t, sides.pop().unwrap_or_default()))
}

/// [`super::clip`] for a held artifact: thread `tid` read at its own store
/// (whether it has a clip, and whose content withholds it from the
/// caller, as [`Vis::filter_clip`] decides of a thread here), then its
/// bytes read by that store ([`ThreadHost::clip`]).
///
/// # Errors
/// `NotFound` for a thread with no clip; the host's.
pub(super) async fn clip(
    s: &AppState,
    vf: VisFor,
    id: &ArtifactId,
    tid: &str,
) -> Result<ClipRead, ApiError> {
    let (t, _) = held_one(s, id, tid).await?;
    if !t.has_clip {
        return Err(CoreError::NotFound.into());
    }
    let withheld = s
        .store_call(move |st| vf.build(st)?.filter_clip(st, &t))
        .await?;
    if let Some(authors) = withheld {
        return Ok(Err(authors));
    }
    let bytes = clax_rt::sendable(s.threads.host().clip(id, tid))
        .await?
        .ok_or(CoreError::NotFound)?;
    Ok(Ok(bytes))
}

/// Makes `write` by `ctx` on `id`'s threads at their own store, checked
/// against this server's rows of the artifact (with version `version`'s,
/// for a new thread), then what follows it here
/// ([`clax_http::thread_host::MovingThreads::after_write`]): its outcome,
/// and what it changed of agents' deliveries.
///
/// # Errors
/// The write's refusal, as a single store's; the host's.
async fn write_there(
    s: &AppState,
    id: &ArtifactId,
    ctx: AuditCtx,
    version: Option<u32>,
    write: ThreadWrite,
) -> Result<(WriteDone, Touched), ApiError> {
    let aid = id.clone();
    let rows = s.store_call(move |st| st.write_rows(&aid, version)).await?;
    let call = ThreadWriteCall { ctx, rows, write };
    let done = clax_rt::sendable(s.threads.host().write(id, call)).await?;
    let touched = clax_rt::sendable(s.threads.after_write(id)).await;
    Ok((done, touched))
}

/// `held` as this server reads it ([`Store::take_held`]).
fn taken(
    st: &Store,
    held: clax_store::thread_calls::HeldThread,
) -> clax_core::Result<(Thread, ThreadSide)> {
    let (mut ts, mut sides) = st.take_held(vec![held])?;
    Ok((
        ts.pop().ok_or(CoreError::NotFound)?,
        sides.pop().unwrap_or_default(),
    ))
}

/// Puts what this server decided of thread `t`'s delivery since `t` was
/// read (sent to an agent, its owner) over it, as [`Store::take_held`]
/// does.
fn delivered(st: &Store, t: &mut Thread, side: &mut ThreadSide) -> clax_core::Result<()> {
    if st.thread_is_summarised(&t.id)?
        && let Some(f) = st.facts_thread(&t.id)?
    {
        t.sent_to_agent = f.sent_to_agent;
        side.target_session_id = st.thread_target(&t.id)?;
    }
    Ok(())
}

/// [`publish_thread`] of a thread read from its own store.
fn publish_held(
    ctx: &clax_realtime::feedback::FeedbackCtx,
    st: &Store,
    t: &Thread,
    side: &ThreadSide,
) {
    match thread_event_views_held(
        st,
        std::slice::from_ref(t),
        std::slice::from_ref(side),
        ctx.codex_push(),
    ) {
        Ok(mut views) => ctx.events.publish(Event::Thread {
            artifact_id: t.artifact_id.clone(),
            thread: views.pop().expect("one view per thread"),
        }),
        Err(e) => {
            tracing::warn!(thread = t.id.as_str(), error = %e, "a thread's change was not announced");
        }
    }
}

/// The view `vis` gives of thread `t` read from its own store.
fn view_of(
    vis: &Vis,
    st: &Store,
    t: &Thread,
    side: &ThreadSide,
    codex: bool,
    with_path: bool,
) -> clax_core::Result<Value> {
    Ok(vis
        .filter_held_threads(
            st,
            std::slice::from_ref(t),
            std::slice::from_ref(side),
            codex,
            with_path,
        )?
        .pop()
        .expect("one view per thread"))
}

fn wire_key(key: &Option<(String, String)>) -> Option<WireKey> {
    key.as_ref().map(|(g, k)| WireKey {
        grant: g.clone(),
        key: k.clone(),
    })
}

/// What [`super::create`] parsed of a new thread.
pub(super) struct NewHeld {
    pub version_n: u32,
    pub anchor: Anchor,
    pub body: String,
    pub clip: Option<Vec<u8>>,
    pub via_page: bool,
    pub clip_error: Option<String>,
}

/// [`super::create`] for a held artifact.
#[allow(clippy::too_many_arguments)]
pub(super) async fn create(
    s: AppState,
    vf: VisFor,
    who: Identity,
    audit: DeferredAudit,
    id: ArtifactId,
    t: NewHeld,
    key: Option<(String, String)>,
    live_page: bool,
    with_path: bool,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let ctx = s.feedback_ctx();
    let aid = id.clone();
    let body = t.body.clone();
    let checked = t.body.clone();
    let via_page = t.via_page;
    let version_n = t.version_n;
    let (vis, audit, name, public_id, hidden) = s
        .store_call(move |st| {
            let vis = vf.build(st)?;
            let audit = audit.resolve(st)?;
            let (name, public_id) = author(st, &who)?;
            let version = match vis.filters() {
                true => st.get_version(&aid, version_n)?,
                false => None,
            };
            let hidden: Vec<String> = match version {
                Some(v) => v
                    .files
                    .keys()
                    .filter(|f| vis.filter_anchor_file(&v, f))
                    .cloned()
                    .collect(),
                None => Vec::new(),
            };
            if !via_page {
                check_named_reads(st, &aid, &checked, live_page)?;
            }
            Ok((vis, audit, name, public_id, hidden))
        })
        .await?;
    use base64::Engine as _;
    let write = ThreadWrite::Create {
        version_n: t.version_n,
        anchor: Box::new(t.anchor),
        author_name: name,
        author_public_id: public_id,
        body: t.body,
        clip: t
            .clip
            .map(|b| base64::engine::general_purpose::STANDARD.encode(b)),
        via_page: t.via_page,
        hidden,
        key: wire_key(&key),
    };
    let (done, touched) = write_there(&s, &id, audit, Some(t.version_n), write).await?;
    let held = done.thread.ok_or(CoreError::NotFound)?;
    // The instance made the new thread's sends as it took the write's
    // outbox; a clax's own server names no unresolved `@name`.
    let named = (!via_page && !s.ticket_gate).then_some(body);
    let (view, unresolved) = s
        .store_call(move |st| {
            let (mut t, mut side) = taken(st, held)?;
            delivered(st, &mut t, &mut side)?;
            publish_held(&ctx, st, &t, &side);
            apply(&ctx, st, &touched);
            let unresolved = match &named {
                Some(b) => st.unresolved_named(&id, b, live_page)?,
                None => Vec::new(),
            };
            let view = view_of(&vis, st, &t, &side, ctx.codex_push(), with_path)?;
            Ok((view, unresolved))
        })
        .await?;
    let mut out = json!({"thread": view});
    if !unresolved.is_empty() {
        out["unresolved_mentions"] = json!(unresolved);
    }
    if let Some(e) = t.clip_error {
        out["clip_error"] = json!(e);
    }
    Ok((StatusCode::CREATED, Json(out)))
}

/// What [`super::comment`] decided of a comment.
pub(super) struct CommentHeld {
    pub agent: bool,
    pub body: String,
    pub via_page: bool,
    pub addressed: bool,
    pub key: Option<(String, String)>,
    pub session: Option<String>,
    pub grant: Option<String>,
    /// A person's comment: who, for ClaxBot's follow-up of the thread
    /// ([`super::super::bot::follow_up`]).
    pub follow: Option<clax_http::auth::Caller>,
}

/// [`super::comment`] for a held artifact.
#[allow(clippy::too_many_arguments)]
pub(super) async fn comment(
    s: AppState,
    vf: VisFor,
    who: Identity,
    audit: DeferredAudit,
    reads: clax_http::agent::ReadRights,
    id: ArtifactId,
    tid: String,
    c: CommentHeld,
    live_page: bool,
    with_path: bool,
) -> Result<Response, ApiError> {
    let (t, side) = held_one(&s, &id, &tid).await?;
    let ctx = s.feedback_ctx();
    let aid = id.clone();
    let body = c.body.clone();
    let owner = side.target_session_id.clone();
    let tc = t.clone();
    // A person's comment: the instance made its sends as it took the
    // write's outbox; a clax's own server names no unresolved `@name`.
    let routed = (!c.agent).then(|| (c.via_page, c.body.clone()));
    let named_here = !s.ticket_gate;
    // Decided here: who writes, and an agent's ownership of the thread.
    let decided = s
        .store_call(move |st| {
            let vis = vf.build(st)?;
            let audit = audit.resolve(st)?;
            if c.agent {
                let sess = agent_session(st, &c.session, c.grant.as_deref())?;
                if !tc.sent_to_agent {
                    return Ok(None);
                }
                st.check_held_not_taken(owner.as_deref(), &sess.id)?;
                let take = st.held_reply_takes(&tc, owner.as_deref(), &sess.id)?;
                let person_name = st.session_person_name(&sess)?;
                let snapshot = SessionSnapshot {
                    id: sess.id.clone(),
                    harness: sess.harness.clone(),
                    person: sess.person.clone(),
                    name: sess.name.clone(),
                    person_name,
                };
                let write = ThreadWrite::Reply {
                    thread_id: tc.id.clone(),
                    session: snapshot,
                    body,
                    take,
                    addressed: c.addressed.then(|| sess.harness.clone()),
                    key: wire_key(&c.key),
                };
                Ok(Some((vis, audit, write, Some((sess, take)))))
            } else {
                if !c.via_page {
                    check_named_reads(st, &aid, &body, live_page)?;
                }
                let (name, public_id) = author(st, &who)?;
                let write = ThreadWrite::Comment {
                    thread_id: tc.id.clone(),
                    author_name: name,
                    author_public_id: public_id,
                    body,
                    via_page: c.via_page,
                    key: wire_key(&c.key),
                };
                Ok(Some((vis, audit, write, None)))
            }
        })
        .await?;
    let Some((vis, audit_ctx, write, agent)) = decided else {
        return Ok(respond(Outcome::Guidance(GUIDANCE_REPLY), StatusCode::OK));
    };
    let was_resolved = t.status == "resolved";
    let (done, mut touched) = write_there(&s, &id, audit_ctx.clone(), None, write).await?;
    let held = done.thread.ok_or(CoreError::NotFound)?;
    let app = s.clone();
    let addressed = c.addressed;
    let follow = c
        .follow
        .filter(|_| done.comment.is_some() || done.before.is_some());
    let bot = s.bot.clone();
    let out = s
        .store_call(move |st| {
            let (mut t, mut side) = taken(st, held)?;
            let comment = match (&done.comment, &done.before) {
                (Some(cm), _) => cm.clone(),
                (None, Some((ktid, cid))) => {
                    if *ktid != tid {
                        return Err(CoreError::invalid(
                            "invalid_args",
                            "this Idempotency-Key made a comment on another thread",
                        ));
                    }
                    t.comments
                        .iter()
                        .find(|x| x.id == *cid)
                        .cloned()
                        .ok_or(CoreError::NotFound)?
                }
                (None, None) => return Err(CoreError::NotFound),
            };
            let mut unresolved = Vec::new();
            if let (Some((via_page, body)), Some(_)) = (&routed, &done.comment) {
                if !via_page && named_here {
                    unresolved = st.unresolved_named(&id, body, live_page)?;
                }
                delivered(st, &mut t, &mut side)?;
            }
            if let Some((sess, take)) = &agent {
                if *take && done.comment.is_some() {
                    touched.merge(st.held_taken(&audit_ctx, &id, &tid, &sess.id)?);
                }
                let seen = clax_store::visibility::Visibility::for_session(st, &sess.id)?;
                let may = |x: &clax_core::model::Artifact| reads.allows(x);
                let readable: Option<&(dyn Fn(&clax_core::model::Artifact) -> bool + Sync)> =
                    reads.filters().then_some(&may);
                touched.merge(st.acknowledge(
                    &audit_ctx,
                    &sess.id,
                    std::slice::from_ref(&tid),
                    &seen,
                    readable,
                )?);
                let changed =
                    ctx.working
                        .thread_done(&sess.id, id.as_str(), &tid, StopReason::Explicit);
                clax_realtime::working::settle(st, &audit_ctx, &ctx.events, &ctx.working, &changed);
            }
            ctx.events.publish(Event::Comment {
                artifact_id: id.as_str().to_string(),
                thread_id: tid.clone(),
                comment: json!(comment),
            });
            apply(&ctx, st, &touched);
            publish_held(&ctx, st, &t, &side);
            if was_resolved && t.status == "open" {
                clax_http::views::question::announce_thread(&app, st, &tid);
            }
            let view = view_of(&vis, st, &t, &side, ctx.codex_push(), with_path)?;
            let mut out =
                json!({"comment": vis.filter_comment(id.as_str(), &comment), "thread": view});
            if addressed {
                out["addressed"] = json!("pending");
            }
            if !unresolved.is_empty() {
                out["unresolved_mentions"] = json!(unresolved);
            }
            // A person's comment on a thread ClaxBot answered, as at one
            // store: a follow-up run, or a place in its queue.
            if let Some(caller) = &follow {
                let bctx = clax_http::bot::caller_ctx(st, caller)?;
                match super::super::bot::follow_up(st, &bot, &bctx, caller, &id, &tid)? {
                    Some(super::super::bot::FollowUp::Started(rid)) => {
                        out["run"] = json!({"id": rid});
                        bot.runs.started(&rid);
                    }
                    Some(super::super::bot::FollowUp::Queued(rid)) => {
                        out["run"] = json!({"id": rid, "queued": true});
                    }
                    None => {}
                }
            }
            Ok(out)
        })
        .await?;
    Ok(respond(Outcome::Done(out), StatusCode::CREATED))
}

/// The view of thread `tid` of `id` as its own store holds it after a
/// change made here (a send), filtered for the caller, and announced.
///
/// # Errors
/// The host's and the store's.
pub(super) async fn changed(
    s: &AppState,
    vf: VisFor,
    id: &ArtifactId,
    tid: &str,
    with_path: bool,
) -> Result<Value, ApiError> {
    let (t, side) = held_one(s, id, tid).await?;
    let ctx = s.feedback_ctx();
    s.store_call(move |st| {
        let vis = vf.build(st)?;
        let (mut t, mut side) = (t, side);
        delivered(st, &mut t, &mut side)?;
        publish_held(&ctx, st, &t, &side);
        view_of(&vis, st, &t, &side, ctx.codex_push(), with_path)
    })
    .await
}

/// [`super::resolve`] for a held artifact.
#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve(
    s: AppState,
    vf: VisFor,
    who: Identity,
    audit: DeferredAudit,
    reads: clax_http::agent::ReadRights,
    id: ArtifactId,
    tid: String,
    agent: bool,
    session: Option<String>,
    grant: Option<String>,
    live: bool,
    with_path: bool,
) -> Result<Response, ApiError> {
    let (t, side) = held_one(&s, &id, &tid).await?;
    let ctx = s.feedback_ctx();
    let owner = side.target_session_id.clone();
    let sent = t.sent_to_agent;
    let tid2 = tid.clone();
    let decided = s
        .store_call(move |st| {
            let vis = vf.build(st)?;
            let mut touched = Touched::default();
            let (write, resolver) = if agent {
                let sess = agent_session(st, &session, grant.as_deref())?;
                if !sent {
                    return Ok(None);
                }
                st.check_held_not_taken(owner.as_deref(), &sess.id)?;
                let write = ThreadWrite::Resolve {
                    thread_id: tid2.clone(),
                    by: format!("agent:{}", sess.harness),
                    person: Some(
                        sess.person
                            .clone()
                            .unwrap_or_else(|| clax_core::visibility::OWNER.to_string()),
                    ),
                    agent: Some((sess.harness.clone(), live)),
                };
                (write, Some(sess))
            } else {
                let by = match acting_viewer(st, &who)? {
                    Some(v) => format!("viewer:{}", v.public_id),
                    None => "viewer:anonymous".to_string(),
                };
                let write = ThreadWrite::Resolve {
                    thread_id: tid2.clone(),
                    by,
                    person: None,
                    agent: None,
                };
                (write, None)
            };
            let audit = audit.resolve(st)?;
            if let Some(sess) = &resolver {
                let seen = clax_store::visibility::Visibility::for_session(st, &sess.id)?;
                let may = |x: &clax_core::model::Artifact| reads.allows(x);
                let readable: Option<&(dyn Fn(&clax_core::model::Artifact) -> bool + Sync)> =
                    reads.filters().then_some(&may);
                touched.merge(st.acknowledge(
                    &audit,
                    &sess.id,
                    std::slice::from_ref(&tid2),
                    &seen,
                    readable,
                )?);
            }
            Ok(Some((vis, audit, write, resolver, touched)))
        })
        .await?;
    let Some((vis, audit, write, resolver, mut touched)) = decided else {
        return Ok(respond(Outcome::Guidance(GUIDANCE_RESOLVE), StatusCode::OK));
    };
    let (done, t2) = write_there(&s, &id, audit.clone(), None, write).await?;
    touched.merge(t2);
    let held = done.thread.ok_or(CoreError::NotFound)?;
    let app = s.clone();
    let out = s
        .store_call(move |st| {
            let (t, side) = taken(st, held)?;
            let changed = match &resolver {
                Some(sess) => {
                    ctx.working
                        .thread_done(&sess.id, id.as_str(), &tid, StopReason::Resolved)
                }
                None => ctx
                    .working
                    .thread_gone(id.as_str(), &tid, StopReason::Resolved),
            };
            clax_realtime::working::settle(st, &audit, &ctx.events, &ctx.working, &changed);
            ctx.events.publish(Event::ThreadResolved {
                artifact_id: id.as_str().to_string(),
                thread_id: tid.clone(),
                resolved_by: t.resolved_by.clone().unwrap_or_default(),
                resolved_at: t.resolved_at.clone().unwrap_or_default(),
            });
            apply(&ctx, st, &touched);
            publish_held(&ctx, st, &t, &side);
            clax_http::views::question::announce_thread(&app, st, &tid);
            Ok(json!({"thread": view_of(&vis, st, &t, &side, ctx.codex_push(), with_path)?}))
        })
        .await?;
    Ok(respond(Outcome::Done(out), StatusCode::OK))
}

/// [`super::reopen`] for a held artifact.
#[allow(clippy::too_many_arguments)]
pub(super) async fn reopen(
    s: AppState,
    vf: VisFor,
    audit: DeferredAudit,
    id: ArtifactId,
    tid: String,
    agent: bool,
    session: Option<String>,
    grant: Option<String>,
    with_path: bool,
) -> Result<Response, ApiError> {
    let (t, _) = held_one(&s, &id, &tid).await?;
    let ctx = s.feedback_ctx();
    let sent = t.sent_to_agent;
    let decided = s
        .store_call(move |st| {
            let vis = vf.build(st)?;
            if agent {
                agent_session(st, &session, grant.as_deref())?;
                if !sent {
                    return Ok(None);
                }
            }
            Ok(Some((vis, audit.resolve(st)?)))
        })
        .await?;
    let Some((vis, audit)) = decided else {
        return Ok(respond(Outcome::Guidance(GUIDANCE_REOPEN), StatusCode::OK));
    };
    let write = ThreadWrite::Reopen {
        thread_id: tid.clone(),
    };
    let (done, touched) = write_there(&s, &id, audit, None, write).await?;
    let held = done.thread.ok_or(CoreError::NotFound)?;
    let app = s.clone();
    let out = s
        .store_call(move |st| {
            let (t, side) = taken(st, held)?;
            apply(&ctx, st, &touched);
            publish_held(&ctx, st, &t, &side);
            clax_http::views::question::announce_thread(&app, st, &tid);
            Ok(json!({"thread": view_of(&vis, st, &t, &side, ctx.codex_push(), with_path)?}))
        })
        .await?;
    Ok(respond(Outcome::Done(out), StatusCode::OK))
}

/// [`super::delete`] for a held artifact.
#[allow(clippy::too_many_arguments)]
pub(super) async fn delete(
    s: AppState,
    audit: DeferredAudit,
    id: ArtifactId,
    tid: String,
    agent: bool,
    session: Option<String>,
    grant: Option<String>,
) -> Result<Response, ApiError> {
    let (t, _) = held_one(&s, &id, &tid).await?;
    let ctx = s.feedback_ctx();
    let sent = t.sent_to_agent;
    let decided = s
        .store_call(move |st| {
            if agent {
                agent_session(st, &session, grant.as_deref())?;
                if !sent {
                    return Ok(None);
                }
            }
            Ok(Some(audit.resolve(st)?))
        })
        .await?;
    let Some(audit) = decided else {
        return Ok(respond(Outcome::Guidance(GUIDANCE_DELETE), StatusCode::OK));
    };
    let write = ThreadWrite::Delete {
        thread_id: tid.clone(),
    };
    let (_, touched) = write_there(&s, &id, audit.clone(), None, write).await?;
    let app = s.clone();
    s.store_call(move |st| {
        let changed = ctx
            .working
            .thread_gone(id.as_str(), &tid, StopReason::Deleted);
        clax_realtime::working::settle(st, &audit, &ctx.events, &ctx.working, &changed);
        ctx.events.publish(Event::ThreadDeleted {
            artifact_id: id.as_str().to_string(),
            thread_id: tid.clone(),
            moved: false,
        });
        apply(&ctx, st, &touched);
        clax_http::views::question::announce_thread(&app, st, &tid);
        Ok(())
    })
    .await?;
    Ok(respond(
        Outcome::Done(json!({"deleted": true, "thread_id": t.id})),
        StatusCode::OK,
    ))
}
