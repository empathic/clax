//! The server's [`ThreadSeam`]: an artifact's threads through
//! [`AppState::threads`], held as a thread route holds them
//! ([`crate::thread_host::MovingThreads::hold`]), read and written at
//! their own store once moved, with what a write changed of this server's
//! rows applied and the thread announced before the write answers, as the
//! thread routes do.

use crate::state::AppState;
use crate::thread_host::{Held, ThreadHost};
use clax_core::audit::AuditCtx;
use clax_core::model::Thread;
use clax_core::{ArtifactId, Event, Result};
use clax_store::thread_calls::{ThreadCall, ThreadWrite, ThreadWriteCall, WriteDone};
use clax_store::thread_seam::{ThreadHold, ThreadSeam, ThreadsAt};

/// [`ThreadSeam`] over a server's state.
pub struct StateThreads(pub AppState);

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ThreadSeam for StateThreads {
    async fn hold(&self, aid: &ArtifactId) -> Result<ThreadHold> {
        let (held, guard) = clax_rt::sendable(self.0.threads.hold(aid)).await?;
        Ok(ThreadHold::new(
            match held {
                Held::Here => ThreadsAt::Here,
                Held::There => ThreadsAt::There,
            },
            guard,
        ))
    }

    async fn thread(&self, aid: &ArtifactId, tid: &str) -> Result<Option<Thread>> {
        let held = clax_rt::sendable(self.0.threads.host().call(
            aid,
            ThreadCall::Get {
                thread_id: tid.to_string(),
            },
        ))
        .await?;
        let (mut ts, _) = self
            .0
            .store
            .call(move |st| st.take_held(held.threads))
            .await?;
        Ok(ts.pop().filter(|t| t.artifact_id == aid.as_str()))
    }

    async fn write(
        &self,
        aid: &ArtifactId,
        ctx: AuditCtx,
        write: ThreadWrite,
    ) -> Result<WriteDone> {
        let s = &self.0;
        let id = aid.clone();
        let rows = s.store.call(move |st| st.write_rows(&id, None)).await?;
        let call = ThreadWriteCall { ctx, rows, write };
        let done = clax_rt::sendable(s.threads.host().write(aid, call)).await?;
        let touched = clax_rt::sendable(s.threads.after_write(aid)).await;
        let (fctx, done2) = (s.feedback_ctx(), done.clone());
        s.store
            .call(move |st| {
                clax_realtime::feedback::apply(&fctx, st, &touched);
                announce(&fctx, st, &done2);
                Ok(())
            })
            .await?;
        Ok(done)
    }
}

/// Tells the artifact's viewers of `done`'s comment and of its thread as
/// it is after it.
fn announce(ctx: &clax_realtime::feedback::FeedbackCtx, st: &clax_store::Store, done: &WriteDone) {
    let Some(held) = &done.thread else {
        return;
    };
    let Ok((ts, sides)) = st.take_held(vec![held.clone()]) else {
        return;
    };
    let Some(t) = ts.first() else {
        return;
    };
    if let Some(c) = &done.comment {
        ctx.events.publish(Event::Comment {
            artifact_id: t.artifact_id.clone(),
            thread_id: t.id.clone(),
            comment: serde_json::json!(c),
        });
    }
    match crate::views::thread::thread_event_views_held(st, &ts, &sides, ctx.codex_push()) {
        Ok(mut views) => ctx.events.publish(Event::Thread {
            artifact_id: t.artifact_id.clone(),
            thread: views.pop().expect("one view per thread"),
        }),
        Err(e) => {
            tracing::warn!(thread = t.id.as_str(), error = %e, "a thread's change was not announced");
        }
    }
}
