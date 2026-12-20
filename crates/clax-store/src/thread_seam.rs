//! Where a caller outside the thread routes reads and writes an
//! artifact's threads: in this store, or in the artifact's own store when
//! they moved there ([`crate::thread_rows`]). ClaxBot reaches its runs'
//! threads through it ([`ThreadSeam`]), so a crate that depends on this one
//! alone reads and writes a moved thread as the routes do; the server's
//! thread host implements it (`clax_http::thread_host`), and
//! [`ThreadsHere`] is the seam of a store that holds every thread itself.
//!
//! A caller first holds the artifact ([`ThreadSeam::hold`]): no move of it
//! starts while the hold lives, so a thread read or written here is not
//! fenced under the caller, and one read there stays there. Then:
//!
//! - [`ThreadsAt::Here`]: the caller reads and writes this store as
//!   before, in its own transactions (ClaxBot's journaled writes,
//!   [`Store::add_comment_journaled`]).
//! - [`ThreadsAt::There`]: [`ThreadSeam::thread`] reads a thread from the
//!   artifact's own store, and [`ThreadSeam::write`] makes a write there
//!   and applies what it changed of this store's rows before it answers.
//!   A ClaxBot write made there is journaled in two steps
//!   ([`Store::app_write_begin`], the write under the call's key
//!   ([`bot_key`]), [`Store::journal_app_write`]), as its document writes
//!   are: a crash between the write and its entry leaves the write, and the
//!   call made again finds it by its key and writes nothing more.

use crate::Store;
use crate::thread_calls::{ThreadWrite, WireKey, WriteDone};
use clax_core::audit::AuditCtx;
use clax_core::model::Thread;
use clax_core::{ArtifactId, CoreError, Result};
use std::sync::Arc;

/// Where an artifact's threads are while a [`ThreadHold`] lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadsAt {
    /// In this store.
    Here,
    /// In the artifact's own store: read and written through the seam.
    There,
}

/// An artifact held by a caller ([`ThreadSeam::hold`]): no move of its
/// threads starts until it is dropped.
pub struct ThreadHold {
    pub at: ThreadsAt,
    _guard: Box<dyn std::any::Any + Send + Sync>,
}

impl ThreadHold {
    /// A hold at `at`, kept by `guard` until dropped.
    #[must_use]
    pub fn new(at: ThreadsAt, guard: impl std::any::Any + Send + Sync) -> ThreadHold {
        ThreadHold {
            at,
            _guard: Box::new(guard),
        }
    }

    /// A hold of threads that never move.
    #[must_use]
    pub fn here() -> ThreadHold {
        ThreadHold::new(ThreadsAt::Here, ())
    }

    #[must_use]
    pub fn there(&self) -> bool {
        self.at == ThreadsAt::There
    }
}

/// Reaches an artifact's threads wherever they are (see the module
/// documentation).
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait ThreadSeam: Send + Sync {
    /// Holds artifact `aid`: where its threads are until the hold is
    /// dropped. A move that stopped is finished first.
    async fn hold(&self, aid: &ArtifactId) -> Result<ThreadHold>;

    /// Thread `tid` of artifact `aid` as its own store holds it, with this
    /// store's delivery over it; `None` for none, or one of another
    /// artifact. Asked only under a hold that answered
    /// [`ThreadsAt::There`].
    async fn thread(&self, aid: &ArtifactId, tid: &str) -> Result<Option<Thread>>;

    /// Makes `write` by `ctx` on artifact `aid`'s threads at its own store,
    /// then applies what it changed of this store's rows, and tells the
    /// artifact's viewers of the thread as it is after it. Asked only under
    /// a hold that answered [`ThreadsAt::There`].
    async fn write(&self, aid: &ArtifactId, ctx: AuditCtx, write: ThreadWrite)
    -> Result<WriteDone>;
}

/// The seam of a store that holds every thread itself: every hold is
/// [`ThreadsAt::Here`], and nothing is asked there.
pub struct ThreadsHere;

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ThreadSeam for ThreadsHere {
    async fn hold(&self, _aid: &ArtifactId) -> Result<ThreadHold> {
        Ok(ThreadHold::here())
    }

    async fn thread(&self, _aid: &ArtifactId, _tid: &str) -> Result<Option<Thread>> {
        Err(CoreError::invalid(
            "threads_here",
            "every thread is held here",
        ))
    }

    async fn write(
        &self,
        _aid: &ArtifactId,
        _ctx: AuditCtx,
        _write: ThreadWrite,
    ) -> Result<WriteDone> {
        Err(CoreError::invalid(
            "threads_here",
            "every thread is held here",
        ))
    }
}

/// The grant ClaxBot's thread writes are keyed under (`comment_keys`).
pub const BOT_GRANT: &str = "claxbot";

/// The key of ClaxBot's write made under the journal entry whose
/// operation ID is `op_id` ([`crate::bot_runs::CallEntry::op_id`]).
#[must_use]
pub fn bot_key(op_id: &str) -> WireKey {
    WireKey {
        grant: BOT_GRANT.to_string(),
        key: op_id.to_string(),
    }
}

/// Thread `tid` of artifact `aid` wherever it is, under `hold`: from
/// `st` when here, else through `seam`.
///
/// # Errors
/// The store's; the seam's.
pub async fn thread_at(
    st: &Arc<Store>,
    seam: &dyn ThreadSeam,
    hold: &ThreadHold,
    aid: &ArtifactId,
    tid: &str,
) -> Result<Option<Thread>> {
    if hold.there() {
        return seam.thread(aid, tid).await;
    }
    let (st, tid) = (st.clone(), tid.to_string());
    let t = st.call(move |st| st.get_thread(&tid)).await?;
    Ok(t.filter(|t| t.artifact_id == aid.as_str()))
}

/// Makes ClaxBot's thread `write` by `ctx` at artifact `aid`'s own store
/// through `seam`, journaled as `entry` in two steps (see the module
/// documentation): the journal's answer, or `guard`; the write; then
/// `guard` again and the entry, valued as the same write made here is
/// (`{comment_id}` for a reply, `null` otherwise). Asked under a hold
/// that answered [`ThreadsAt::There`].
///
/// # Errors
/// `guard`'s; the seam's; the store's.
pub async fn write_journaled(
    st: &Store,
    seam: &dyn ThreadSeam,
    aid: &ArtifactId,
    ctx: AuditCtx,
    entry: &crate::bot_runs::CallEntry,
    guard: crate::bot_runs::Guard<'_>,
    write: ThreadWrite,
) -> Result<crate::bot_runs::Journaled> {
    if let Some(prev) = st.app_write_begin(entry, guard)? {
        return Ok(prev);
    }
    let reply = matches!(write, ThreadWrite::BotReply { .. });
    let done = seam.write(aid, ctx, write).await?;
    let value = if reply {
        let id = done.comment.map(|c| c.id).or(done.before.map(|(_, c)| c));
        serde_json::json!({ "comment_id": id })
    } else {
        serde_json::Value::Null
    };
    st.journal_app_write(entry, guard, value)
}
