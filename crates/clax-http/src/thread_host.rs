//! Where each artifact's threads are held: by this server's own store (a
//! local daemon, where nothing moves), or by a store of the artifact's own
//! (on the Worker, the database of the clax's shell object), which takes
//! them over once ([`clax_store::thread_rows`]). A [`ThreadHost`] reaches
//! that store; [`LocalThreads`] is the daemon's.
//!
//! [`MovingThreads`] is the instance's side of the one-time move. Every
//! request that touches an artifact's threads at the instance first holds
//! the artifact ([`MovingThreads::hold`]): many requests hold it at once,
//! and a move holds it alone, from the fence to the forget. A request
//! that arrives while a move runs waits for it and then finds the threads
//! moved; a move stopped part-way (the process ended) is resumed by the
//! first request that holds the artifact after, before it goes on. So no
//! request ever meets the store's fence (`threads_moved`), and none sees
//! the threads missing because a move is under way or has not happened.
//! The thread routes hold their artifact through
//! [`crate::state::AppState::threads`]. For an artifact whose threads
//! moved, a read of them (a list, one thread) is answered from their own
//! store by one typed call ([`ThreadHost::call`],
//! [`clax_store::thread_calls`]), the instance rendering the view with its
//! own rows and visibility code; every other thread route is refused (503
//! `threads_elsewhere`) until its call exists.
//!
//! Nothing in this build begins a move: [`MovingThreads::move_threads`]
//! has no caller outside tests, and the store refuses every move while
//! [`clax_store::thread_rows::UNMOVED`] lists anything. A move is
//! triggered only once the Worker's wiring of a clax's shell object
//! lands.

use clax_core::{ArtifactId, CoreError, Result};
use clax_store::Store;
use clax_store::app_data::Fold;
use clax_store::thread_calls::{HeldThreads, ThreadCall};
use clax_store::thread_rows::ClaxOp;
use clax_store::thread_rows::MoveState;
use clax_store::thread_rows::ThreadExport;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Reaches the stores that hold artifacts' threads, as
/// [`crate::app_data_host::AppDataHost`] reaches their documents' and
/// [`crate::site_host::SiteHost`] their sites'.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait ThreadHost: Send + Sync {
    /// Whether this server's own store holds every artifact's threads:
    /// then nothing moves and the other calls are never made.
    fn held_here(&self) -> bool;

    /// Hands artifact `aid`'s thread rows to its own store, which has taken
    /// them in when this returns `Ok`
    /// ([`clax_store::Store::import_threads`] there).
    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()>;

    /// The newest viewer fold artifact `aid`'s threads reflect in its own
    /// store ([`clax_store::Store::thread_fold_mark`] there).
    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64>;

    /// Applies `folds` to artifact `aid`'s threads in its own store; the
    /// newest fold they then reflect ([`clax_store::Store::fold_threads`]).
    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64>;

    /// Hands artifact `aid`'s own store the instance's operations on its
    /// threads, which it applies in order, each once
    /// ([`clax_store::Store::apply_thread_ops`] there); how many it
    /// applied. It refuses operations on another artifact's threads.
    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize>;

    /// The oldest `limit` operations of artifact `aid`'s outbox in its own
    /// store ([`clax_store::Store::clax_outbox`] there).
    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>>;

    /// Drops artifact `aid`'s outbox operations up to `seq` in its own
    /// store, which the instance applied
    /// ([`clax_store::Store::clax_outbox_taken`] there).
    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()>;

    /// Answers `call` on artifact `aid`'s threads from its own store
    /// ([`clax_store::Store::serve_thread_call`] there), which answers for
    /// that artifact's threads alone.
    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> Result<HeldThreads>;
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl<T: ThreadHost + ?Sized> ThreadHost for Arc<T> {
    fn held_here(&self) -> bool {
        (**self).held_here()
    }

    async fn import(&self, aid: &ArtifactId, rows: ThreadExport) -> Result<()> {
        (**self).import(aid, rows).await
    }

    async fn fold_mark(&self, aid: &ArtifactId) -> Result<i64> {
        (**self).fold_mark(aid).await
    }

    async fn fold(&self, aid: &ArtifactId, folds: Vec<Fold>) -> Result<i64> {
        (**self).fold(aid, folds).await
    }

    async fn hand(&self, aid: &ArtifactId, ops: Vec<ClaxOp>) -> Result<usize> {
        (**self).hand(aid, ops).await
    }

    async fn outbox(&self, aid: &ArtifactId, limit: usize) -> Result<Vec<ClaxOp>> {
        (**self).outbox(aid, limit).await
    }

    async fn outbox_taken(&self, aid: &ArtifactId, seq: i64) -> Result<()> {
        (**self).outbox_taken(aid, seq).await
    }

    async fn call(&self, aid: &ArtifactId, call: ThreadCall) -> Result<HeldThreads> {
        (**self).call(aid, call).await
    }
}

/// The instance's side of the move over the deployment's host, as
/// [`crate::state::AppState::threads`] carries it.
pub type Threads = MovingThreads<Arc<dyn ThreadHost>>;

/// Most operations one call hands or takes.
pub const OPS_PER_CALL: usize = 100;

/// This server's own store holds every artifact's threads.
pub struct LocalThreads;

fn here() -> CoreError {
    CoreError::Io(std::io::Error::other(
        "this server's own store holds every artifact's threads",
    ))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl ThreadHost for LocalThreads {
    fn held_here(&self) -> bool {
        true
    }

    async fn import(&self, _aid: &ArtifactId, _rows: ThreadExport) -> Result<()> {
        Err(here())
    }

    async fn fold_mark(&self, _aid: &ArtifactId) -> Result<i64> {
        Err(here())
    }

    async fn fold(&self, _aid: &ArtifactId, _folds: Vec<Fold>) -> Result<i64> {
        Err(here())
    }

    async fn hand(&self, _aid: &ArtifactId, _ops: Vec<ClaxOp>) -> Result<usize> {
        Err(here())
    }

    async fn outbox(&self, _aid: &ArtifactId, _limit: usize) -> Result<Vec<ClaxOp>> {
        Err(here())
    }

    async fn outbox_taken(&self, _aid: &ArtifactId, _seq: i64) -> Result<()> {
        Err(here())
    }

    async fn call(&self, _aid: &ArtifactId, _call: ThreadCall) -> Result<HeldThreads> {
        Err(here())
    }
}

/// Where a held artifact's threads are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// In this server's own store: the request reads and writes them here.
    Here,
    /// In the artifact's own store: the request is handed there.
    There,
}

/// Set on a request whose artifact's threads a store of their own holds,
/// which the route reads through [`ThreadHost::call`] rather than this
/// server's store.
#[derive(Clone, Copy, Debug)]
pub struct HeldThere;

type Lock = Arc<tokio::sync::RwLock<()>>;

/// An artifact held by a request ([`MovingThreads::hold`]): no move of it
/// starts until every such guard is dropped.
pub struct Guard {
    _read: tokio::sync::OwnedRwLockReadGuard<()>,
}

/// The instance's side of the move (see the module docs).
pub struct MovingThreads<H: ThreadHost> {
    inner: H,
    store: Arc<Store>,
    locks: Mutex<HashMap<String, Lock>>,
    /// Each moved artifact's fold mark in its own store, as it last answered.
    marks: Mutex<HashMap<String, i64>>,
}

impl<H: ThreadHost> MovingThreads<H> {
    pub fn new(inner: H, store: Arc<Store>) -> MovingThreads<H> {
        MovingThreads {
            inner,
            store,
            locks: Mutex::new(HashMap::new()),
            marks: Mutex::new(HashMap::new()),
        }
    }

    /// The host it moves through.
    pub fn host(&self) -> &H {
        &self.inner
    }

    fn lock_of(&self, aid: &ArtifactId) -> Lock {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(aid.as_str().to_string())
            .or_default()
            .clone()
    }

    async fn state(&self, aid: &ArtifactId) -> Result<Option<MoveState>> {
        let id = aid.clone();
        self.store.call(move |st| st.threads_move_state(&id)).await
    }

    /// Holds artifact `aid` for a request (see the module docs): waits for
    /// a move of it to finish, resumes one that stopped, and answers where
    /// its threads are, with the guard the request keeps while it reads or
    /// writes them.
    ///
    /// # Errors
    /// The store's and the host's, when a stopped move does not resume:
    /// the request fails rather than meet the fence, and the next one
    /// tries again.
    pub async fn hold(&self, aid: &ArtifactId) -> Result<(Held, Guard)> {
        if self.inner.held_here() {
            let read = self.lock_of(aid).read_owned().await;
            return Ok((Held::Here, Guard { _read: read }));
        }
        loop {
            let lock = self.lock_of(aid);
            let read = lock.clone().read_owned().await;
            match self.state(aid).await? {
                None => return Ok((Held::Here, Guard { _read: read })),
                Some(MoveState::Moved) => {
                    self.catch_up(aid).await?;
                    return Ok((Held::There, Guard { _read: read }));
                }
                Some(MoveState::Moving) => {
                    // A move that stopped: finish it alone, then look again.
                    drop(read);
                    let _alone = lock.write_owned().await;
                    self.finish(aid).await?;
                }
            }
        }
    }

    /// Moves artifact `aid`'s threads to its own store, alone (no request
    /// holds it meanwhile): fences them, then exports, imports and forgets
    /// ([`clax_store::thread_rows`]). One moved already is left as it is.
    ///
    /// # Errors
    /// `threads_not_movable` while the store refuses the move (nothing is
    /// fenced, the threads stay here); the store's and the host's after
    /// the fence, when the move stays begun and the next
    /// [`MovingThreads::hold`] resumes it.
    pub async fn move_threads(&self, aid: &ArtifactId) -> Result<()> {
        if self.inner.held_here() {
            return Ok(());
        }
        let _alone = self.lock_of(aid).write_owned().await;
        let id = aid.clone();
        match self
            .store
            .call(move |st| st.begin_threads_move(&id))
            .await?
        {
            MoveState::Moved => Ok(()),
            MoveState::Moving => self.finish(aid).await,
        }
    }

    /// Hands moved artifact `aid`'s own store what the instance wrote of
    /// its threads and has not handed yet ([`clax_store::Store::threads_inbound`]:
    /// a publish's version links), in order, and drops each batch it took.
    /// A publish never waits on this: it writes the instance's side and
    /// queues the rest, which reaches the store before its next request
    /// ([`MovingThreads::hold`]) or when the host calls
    /// [`MovingThreads::settle`].
    ///
    /// # Errors
    /// The store's and the host's; what was not taken stays queued.
    pub async fn hand_inbound(&self, aid: &ArtifactId) -> Result<()> {
        loop {
            let id = aid.clone();
            let ops = self
                .store
                .call(move |st| st.threads_inbound(&id, OPS_PER_CALL))
                .await?;
            let Some(last) = ops.last().map(|o| o.seq) else {
                return Ok(());
            };
            let full = ops.len() == OPS_PER_CALL;
            self.inner.hand(aid, ops).await?;
            let id = aid.clone();
            self.store
                .call(move |st| st.threads_inbound_taken(&id, last))
                .await?;
            if !full {
                return Ok(());
            }
        }
    }

    /// Applies at the instance moved artifact `aid`'s outbox in its own
    /// store (audit records, inbox items and read marks, its threads'
    /// summaries: [`clax_store::Store::apply_clax_ops`]), each once, and
    /// drops what was applied there.
    ///
    /// # Errors
    /// The store's and the host's; what was not applied stays in the
    /// outbox, and applying it again changes nothing.
    pub async fn take_outbox(&self, aid: &ArtifactId) -> Result<()> {
        loop {
            let ops = self.inner.outbox(aid, OPS_PER_CALL).await?;
            let Some(last) = ops.last().map(|o| o.seq) else {
                return Ok(());
            };
            let full = ops.len() == OPS_PER_CALL;
            let id = aid.clone();
            self.store
                .call(move |st| st.apply_clax_ops(&id, &ops))
                .await?;
            self.inner.outbox_taken(aid, last).await?;
            if !full {
                return Ok(());
            }
        }
    }

    /// Both ways at once for a moved artifact: what the instance queued
    /// for its store, then its store's outbox. The host calls it after a
    /// request reached the store and from its own timer; nothing for an
    /// artifact whose threads are here.
    ///
    /// # Errors
    /// As [`MovingThreads::hand_inbound`] and [`MovingThreads::take_outbox`].
    pub async fn settle(&self, aid: &ArtifactId) -> Result<()> {
        if self.inner.held_here() || self.state(aid).await? != Some(MoveState::Moved) {
            return Ok(());
        }
        self.hand_inbound(aid).await?;
        self.take_outbox(aid).await
    }

    /// Hands artifact `aid`'s own store the viewer folds logged past the
    /// newest its threads reflect, before a request reaches them, as
    /// [`crate::app_data_host::MovingAppData`] does for its documents.
    async fn catch_up_folds(&self, aid: &ArtifactId) -> Result<()> {
        let newest = self.store.call(|st| st.fold_newest()).await?;
        let known = self
            .marks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(aid.as_str())
            .copied();
        if newest == 0 || known.is_some_and(|m| m >= newest) {
            return Ok(());
        }
        let mark = match known {
            Some(m) => m,
            None => self.inner.fold_mark(aid).await?,
        };
        let mark = if mark < newest {
            let folds = self
                .store
                .call(move |st| st.app_data_folds_after(mark))
                .await?;
            self.inner.fold(aid, folds).await?
        } else {
            mark
        };
        self.marks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(aid.as_str().to_string(), mark);
        Ok(())
    }

    /// [`MovingThreads::catch_up_folds`], then the instance's queued
    /// operations: both reach the store before a request does.
    async fn catch_up(&self, aid: &ArtifactId) -> Result<()> {
        self.catch_up_folds(aid).await?;
        self.hand_inbound(aid).await
    }

    /// Steps 2 to 4 of a begun move; the caller holds the artifact alone.
    async fn finish(&self, aid: &ArtifactId) -> Result<()> {
        if self.state(aid).await? != Some(MoveState::Moving) {
            return Ok(());
        }
        let id = aid.clone();
        let rows = self.store.call(move |st| st.export_threads(&id)).await?;
        self.inner.import(aid, rows).await?;
        let id = aid.clone();
        self.store.call(move |st| st.forget_threads(&id)).await
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
