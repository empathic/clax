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
//! own rows and visibility code; a write by a typed write call
//! ([`ThreadHost::write`]), a clip's bytes by [`ThreadHost::clip`]; a
//! thread route no call serves is refused (503 `threads_elsewhere`).
//!
//! A move begins at an artifact's first thread request at the instance
//! (lazily, in [`MovingThreads::hold`]) and from the host's timer, a batch
//! of artifacts at a time ([`pass`], wanted whenever [`next_pass`] finds
//! something owed), as each clax's access record moves
//! (`crate::access_host`). Every artifact's threads move but those the
//! store refuses (`clax_store::thread_rows::move_refusal`), which stay
//! here.
//!
//! # The clax's side
//!
//! A server that serves one clax from the clax's own object (the Worker's
//! shell object) holds the clax's threads through
//! [`MovingThreads::clax_side`]: a read of them is answered from the
//! clax's thread store by the same typed call, and a clax whose threads
//! have not moved there yet has the instance move them first
//! ([`ThreadHost::ensure_moved`]). Such a server keeps no thread rows of
//! its own, so a clax the instance keeps the threads of
//! (`threads_not_movable`) is refused there (503 `threads_elsewhere`).
//!
//! # The wire
//!
//! A host that reaches a thread store in another process sends each call
//! as a [`ThreadOp`], which the store's side answers with [`serve`] as a
//! [`ThreadReply`].

use clax_core::{ArtifactId, CoreError, Result};
use clax_store::Store;
use clax_store::app_data::Fold;
use clax_store::thread_calls::{HeldThreads, ThreadCall, ThreadWriteCall, WriteDone};
use clax_store::thread_rows::ClaxOp;
use clax_store::thread_rows::MoveState;
use clax_store::thread_rows::ThreadExport;
use clax_store::thread_transfer::{Carried, CarryStep};
use serde::{Deserialize, Serialize};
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

    /// Hands artifact `aid`'s thread rows to its own store, which holds
    /// them when this returns `Ok`: taken in now, or by an earlier import
    /// of the same move, written since ([`import_into`] there).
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

    /// Makes `call`, a write of artifact `aid`'s threads its caller
    /// decided, at its own store
    /// ([`clax_store::Store::serve_thread_write`] there); what it changed
    /// of the instance's rows waits in that store's outbox.
    async fn write(&self, _aid: &ArtifactId, _call: ThreadWriteCall) -> Result<WriteDone> {
        Err(CoreError::invalid(
            "threads_elsewhere",
            "this host makes no thread write",
        ))
    }

    /// Whether artifact `aid`'s own store holds its threads
    /// ([`clax_store::Store::threads_held`] there): false for one that
    /// holds no thread store yet.
    async fn holds(&self, _aid: &ArtifactId) -> Result<bool> {
        Ok(false)
    }

    /// Tells the instance that artifact `aid`'s own store wrote its
    /// threads, so it takes the store's outbox now
    /// ([`MovingThreads::after_write`] on a clax's own server). A host of
    /// the instance's side has no one to tell.
    async fn wrote(&self, _aid: &ArtifactId) -> Result<()> {
        Ok(())
    }

    /// Has the instance move artifact `aid`'s threads to its own store, if
    /// they have not moved: what a clax's own server does before it reads
    /// threads it does not hold yet ([`MovingThreads::clax_side`]). A host
    /// of the instance's side has nothing to ask.
    ///
    /// # Errors
    /// `NotFound` for an artifact the instance does not hold;
    /// `threads_not_movable` when it keeps them; the host's.
    async fn ensure_moved(&self, _aid: &ArtifactId) -> Result<()> {
        Err(CoreError::invalid(
            "threads_not_movable",
            "this host does not ask the instance to move threads",
        ))
    }

    /// Makes `step` of a re-filed thread's transfer at artifact `aid`'s own
    /// store ([`clax_store::Store::carry_step`] there).
    async fn carry(&self, _aid: &ArtifactId, _step: CarryStep) -> Result<Carried> {
        Err(CoreError::invalid(
            "threads_elsewhere",
            "this host carries no thread between stores",
        ))
    }

    /// The clip of thread `tid` of artifact `aid`, read by its own store
    /// from the content store it writes clips to
    /// ([`clax_store::Store::read_clip_async`] there): `None` for a thread
    /// with no clip, or not one of the artifact's.
    async fn clip(&self, _aid: &ArtifactId, _tid: &str) -> Result<Option<Vec<u8>>> {
        Err(CoreError::invalid(
            "threads_elsewhere",
            "this host reads no clip of a thread store",
        ))
    }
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

    async fn holds(&self, aid: &ArtifactId) -> Result<bool> {
        (**self).holds(aid).await
    }

    async fn write(&self, aid: &ArtifactId, call: ThreadWriteCall) -> Result<WriteDone> {
        (**self).write(aid, call).await
    }

    async fn ensure_moved(&self, aid: &ArtifactId) -> Result<()> {
        (**self).ensure_moved(aid).await
    }

    async fn wrote(&self, aid: &ArtifactId) -> Result<()> {
        (**self).wrote(aid).await
    }

    async fn carry(&self, aid: &ArtifactId, step: CarryStep) -> Result<Carried> {
        (**self).carry(aid, step).await
    }

    async fn clip(&self, aid: &ArtifactId, tid: &str) -> Result<Option<Vec<u8>>> {
        (**self).clip(aid, tid).await
    }
}

/// One call on an artifact's thread store, as a host sends it to the
/// store's side, which answers it with [`serve`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ThreadOp {
    /// [`ThreadHost::import`].
    Import { rows: ThreadExport },
    /// [`ThreadHost::fold_mark`].
    FoldMark,
    /// [`ThreadHost::fold`].
    Fold { folds: Vec<Fold> },
    /// [`ThreadHost::hand`].
    Hand { ops: Vec<ClaxOp> },
    /// [`ThreadHost::outbox`].
    Outbox { limit: usize },
    /// [`ThreadHost::outbox_taken`].
    OutboxTaken { seq: i64 },
    /// [`ThreadHost::call`].
    Call { call: ThreadCall },
    /// [`ThreadHost::holds`].
    Holds,
    /// [`ThreadHost::write`], answered by [`serve_async`] alone.
    Write { call: Box<ThreadWriteCall> },
    /// [`ThreadHost::carry`].
    Carry { step: CarryStep },
    /// [`ThreadHost::clip`], answered by [`serve_async`] alone.
    Clip { thread_id: String },
}

/// A thread store's answer to a [`ThreadOp`].
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum ThreadReply {
    /// An import or a drop of the outbox, done.
    Done,
    /// The newest viewer fold the threads reflect.
    Mark { mark: i64 },
    /// How many operations it applied.
    Applied { count: usize },
    /// The outbox's oldest operations.
    Ops { ops: Vec<ClaxOp> },
    /// The threads a call read.
    Held { held: HeldThreads },
    /// Whether it holds the artifact's threads.
    Holds { holds: bool },
    /// What a write did.
    Written { done: Box<WriteDone> },
    /// A write refused, as its store refused it ([`Refusal`]).
    Refused { refusal: Refusal },
    /// What a step of a thread's transfer did.
    Carried { carried: Carried },
    /// A thread's clip, base64 (`None`: it has none).
    Clip {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clip: Option<String>,
    },
}

/// A thread write's refusal as it crosses to its caller, which answers the
/// request as a single store's refusal is answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Refusal {
    NotFound,
    ThreadTaken { name: String },
    QueueReport { queue_id: String },
    Invalid { code: String, message: String },
}

/// The codes a thread write refuses with ([`Refusal::Invalid`]), as their
/// `'static` names; one not listed comes back as `thread_refused`.
const WRITE_CODES: &[&str] = &[
    "comments_off",
    "invalid_anchor",
    "unknown_version",
    "invalid_comment",
    "invalid_author_kind",
    "invalid_clip",
    "invalid_args",
    "unknown_session",
    "threads_written",
    "clax_rows",
    "thread_write",
];

impl Refusal {
    /// `e` as it crosses, when a write's refusal is one ([`Refusal`]);
    /// `None` for a failure, which stays one.
    pub fn of(e: &CoreError) -> Option<Refusal> {
        Some(match e {
            CoreError::NotFound => Refusal::NotFound,
            CoreError::ThreadTaken { name } => Refusal::ThreadTaken { name: name.clone() },
            CoreError::QueueReport { queue_id } => Refusal::QueueReport {
                queue_id: queue_id.clone(),
            },
            CoreError::Invalid { code, message } => Refusal::Invalid {
                code: (*code).to_string(),
                message: message.clone(),
            },
            _ => return None,
        })
    }

    /// The refusal as its store made it.
    pub fn error(self) -> CoreError {
        match self {
            Refusal::NotFound => CoreError::NotFound,
            Refusal::ThreadTaken { name } => CoreError::ThreadTaken { name },
            Refusal::QueueReport { queue_id } => CoreError::QueueReport { queue_id },
            Refusal::Invalid { code, message } => CoreError::Invalid {
                code: WRITE_CODES
                    .iter()
                    .find(|c| **c == code)
                    .copied()
                    .unwrap_or("thread_refused"),
                message,
            },
        }
    }
}

fn unexpected(what: &str) -> CoreError {
    CoreError::Io(std::io::Error::other(format!(
        "a thread store answered other than {what}"
    )))
}

impl ThreadReply {
    pub fn mark(self) -> Result<i64> {
        match self {
            ThreadReply::Mark { mark } => Ok(mark),
            _ => Err(unexpected("a fold mark")),
        }
    }

    pub fn applied(self) -> Result<usize> {
        match self {
            ThreadReply::Applied { count } => Ok(count),
            _ => Err(unexpected("a count")),
        }
    }

    pub fn ops(self) -> Result<Vec<ClaxOp>> {
        match self {
            ThreadReply::Ops { ops } => Ok(ops),
            _ => Err(unexpected("operations")),
        }
    }

    pub fn held(self) -> Result<HeldThreads> {
        match self {
            ThreadReply::Held { held } => Ok(held),
            _ => Err(unexpected("threads")),
        }
    }

    pub fn holds(self) -> Result<bool> {
        match self {
            ThreadReply::Holds { holds } => Ok(holds),
            _ => Err(unexpected("whether it holds them")),
        }
    }

    pub fn carried(self) -> Result<Carried> {
        match self {
            ThreadReply::Carried { carried } => Ok(carried),
            _ => Err(unexpected("a transfer's step")),
        }
    }

    pub fn clip(self) -> Result<Option<Vec<u8>>> {
        use base64::Engine as _;
        match self {
            ThreadReply::Clip { clip: None } => Ok(None),
            ThreadReply::Clip { clip: Some(b) } => base64::engine::general_purpose::STANDARD
                .decode(b)
                .map(Some)
                .map_err(|_| unexpected("a clip in base64")),
            _ => Err(unexpected("a clip")),
        }
    }

    pub fn written(self) -> Result<WriteDone> {
        match self {
            ThreadReply::Written { done } => Ok(*done),
            ThreadReply::Refused { refusal } => Err(refusal.error()),
            _ => Err(unexpected("a write's outcome")),
        }
    }
}

/// Takes artifact `aid`'s thread rows `rows` into `st`, their own store,
/// as a move's import ([`clax_store::Store::import_threads`]). A store
/// that wrote the artifact's threads since an earlier import (refused
/// there, `threads_written`) is answered as done, taking nothing in: it
/// holds this move's rows already and is ahead of them. The instance
/// fences an artifact's rows from the move's start to its forget, and an
/// artifact's threads move once, so every import of the move hands the
/// same rows (a viewer fold aside, which the store applies past the fold
/// its rows reflect, and a delivery change, which reaches it as
/// `thread.delivery`), and only an import marks a store as holding them
/// (`threads_held`). A move stopped after its import, whose store took
/// a write since, so goes on to its forget.
///
/// # Errors
/// The store's.
pub fn import_into(st: &Store, aid: &ArtifactId, rows: &ThreadExport) -> Result<()> {
    match st.import_threads(aid, rows) {
        Err(CoreError::Invalid {
            code: "threads_written",
            ..
        }) => Ok(()),
        done => done,
    }
}

/// Answers `op` on artifact `aid`'s threads from `st`, the store that
/// holds them (or takes them in, for an import): the store's side of
/// every [`ThreadHost`] call.
///
/// # Errors
/// The store's.
pub fn serve(st: &Store, aid: &ArtifactId, op: ThreadOp) -> Result<ThreadReply> {
    Ok(match op {
        ThreadOp::Import { rows } => {
            import_into(st, aid, &rows)?;
            ThreadReply::Done
        }
        ThreadOp::FoldMark => ThreadReply::Mark {
            mark: st.thread_fold_mark(aid)?,
        },
        ThreadOp::Fold { folds } => ThreadReply::Mark {
            mark: st.fold_threads(aid, &folds)?,
        },
        ThreadOp::Hand { ops } => ThreadReply::Applied {
            count: st.apply_thread_ops(aid, &ops)?,
        },
        ThreadOp::Outbox { limit } => ThreadReply::Ops {
            ops: st.clax_outbox(aid, limit)?,
        },
        ThreadOp::OutboxTaken { seq } => {
            st.clax_outbox_taken(aid, seq)?;
            ThreadReply::Done
        }
        ThreadOp::Call { call } => ThreadReply::Held {
            held: st.serve_thread_call(aid, &call)?,
        },
        ThreadOp::Holds => ThreadReply::Holds {
            holds: st.threads_held(aid)?,
        },
        ThreadOp::Carry { step } => ThreadReply::Carried {
            carried: st.carry_step(aid, &step)?,
        },
        ThreadOp::Write { .. } | ThreadOp::Clip { .. } => {
            return Err(CoreError::invalid(
                "thread_write",
                "a thread write or a clip is answered by serve_async",
            ));
        }
    })
}

/// [`serve`], a write ([`ThreadOp::Write`]) and a clip's read
/// ([`ThreadOp::Clip`]), which await the store's content (a new thread's
/// clip, a deleted one's, the clip read).
///
/// # Errors
/// The store's.
pub async fn serve_async(st: Arc<Store>, aid: ArtifactId, op: ThreadOp) -> Result<ThreadReply> {
    match op {
        ThreadOp::Write { call } => {
            match st
                .call_async(move |st| async move { st.serve_thread_write(&aid, *call).await })
                .await
            {
                Ok(done) => Ok(ThreadReply::Written {
                    done: Box::new(done),
                }),
                Err(e) => match Refusal::of(&e) {
                    Some(refusal) => Ok(ThreadReply::Refused { refusal }),
                    None => Err(e),
                },
            }
        }
        ThreadOp::Clip { thread_id } => {
            use base64::Engine as _;
            let clip = st
                .call_async(move |st| async move { st.read_clip_async(&aid, &thread_id).await })
                .await?;
            Ok(ThreadReply::Clip {
                clip: clip.map(|b| base64::engine::general_purpose::STANDARD.encode(b)),
            })
        }
        op => st.call(move |st| serve(st, &aid, op)).await,
    }
}

/// The instance's side of the move over the deployment's host, as
/// [`crate::state::AppState::threads`] carries it.
pub type Threads = MovingThreads<Arc<dyn ThreadHost>>;

/// Most operations one call hands or takes.
pub const OPS_PER_CALL: usize = 100;

/// Most transfers [`MovingThreads::carry_transfers`] reads at once.
pub const TRANSFERS_PER_CALL: usize = 50;

/// How long after a [`pass`] in which every artifact it tried failed the
/// next is wanted ([`next_pass`]).
pub const PASS_RETRY: chrono::TimeDelta = chrono::TimeDelta::seconds(60);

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

/// Which side of the move a server is on (see the module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    /// The instance's: it moves artifacts' threads out of its store.
    Instance,
    /// A clax's own server's: it reads its clax's threads from the clax's
    /// thread store, which the instance moves them to.
    Clax,
}

/// The instance's side of the move (see the module docs).
pub struct MovingThreads<H: ThreadHost> {
    inner: H,
    store: Arc<Store>,
    side: Side,
    locks: Mutex<HashMap<String, Lock>>,
    /// Each moved artifact's fold mark in its own store, as it last answered.
    marks: Mutex<HashMap<String, i64>>,
    /// The last artifact a [`pass`] moved or tried, which the next starts
    /// after.
    after: Mutex<Option<String>>,
    /// When the last [`pass`] ran, if every artifact it tried failed.
    failed_at: Mutex<Option<chrono::DateTime<chrono::Utc>>>,
    /// Held while a re-filed thread's transfer is carried: one at a time.
    carrying: tokio::sync::Mutex<()>,
}

impl<H: ThreadHost> MovingThreads<H> {
    pub fn new(inner: H, store: Arc<Store>) -> MovingThreads<H> {
        MovingThreads {
            inner,
            store,
            side: Side::Instance,
            locks: Mutex::new(HashMap::new()),
            marks: Mutex::new(HashMap::new()),
            after: Mutex::new(None),
            failed_at: Mutex::new(None),
            carrying: tokio::sync::Mutex::new(()),
        }
    }

    /// A clax's own server's side (see the module docs' The clax's side):
    /// its clax's threads read through `inner`, the clax's thread store;
    /// `store`, the server's own, moves nothing.
    pub fn clax_side(inner: H, store: Arc<Store>) -> MovingThreads<H> {
        MovingThreads {
            side: Side::Clax,
            ..MovingThreads::new(inner, store)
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
        if self.side == Side::Clax {
            return self.hold_at_clax(aid).await;
        }
        let mut tried = false;
        loop {
            let lock = self.lock_of(aid);
            let read = lock.clone().read_owned().await;
            match self.state(aid).await? {
                // Moved at its first request; one the store refuses stays
                // here.
                None if !tried => {
                    drop(read);
                    tried = true;
                    match self.move_threads(aid).await {
                        Ok(()) | Err(CoreError::Invalid { .. }) => {}
                        Err(e) => return Err(e),
                    }
                }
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

    /// [`MovingThreads::hold`] on a clax's own server: its clax's threads
    /// are always in the clax's thread store, moved there first when they
    /// are not yet.
    ///
    /// # Errors
    /// `threads_not_movable` when the instance keeps them; `NotFound` for
    /// a clax the instance does not hold; the host's.
    async fn hold_at_clax(&self, aid: &ArtifactId) -> Result<(Held, Guard)> {
        let read = self.lock_of(aid).read_owned().await;
        if !self.inner.holds(aid).await? {
            self.inner.ensure_moved(aid).await?;
        }
        Ok((Held::There, Guard { _read: read }))
    }

    /// Moves artifact `aid`'s threads to its own store, alone (no request
    /// holds it meanwhile): fences them, then exports, imports and forgets
    /// ([`clax_store::thread_rows`]). One moved already is left as it is.
    ///
    /// # Errors
    /// `threads_not_movable` when the store refuses the move (nothing is
    /// fenced, the threads stay here); the store's and the host's after
    /// the fence, when the move stays begun and the next
    /// [`MovingThreads::hold`] resumes it.
    pub async fn move_threads(&self, aid: &ArtifactId) -> Result<()> {
        if self.inner.held_here() || self.side == Side::Clax {
            return Ok(());
        }
        let _alone = self.lock_of(aid).write_owned().await;
        let id = aid.clone();
        let begun = self
            .store
            .call(move |st| st.begin_threads_move(&id))
            .await?;
        match begun {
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
    /// Nothing while the artifact's move is under way or stopped (between
    /// its import, from which its store takes writes, and its forget): the
    /// forget writes the instance's summaries of its threads from the
    /// instance's own rows, which would replace a newer summary taken
    /// before it. The outbox waits in the store, and the move takes it
    /// once it forgot ([`MovingThreads::hold`]).
    ///
    /// # Errors
    /// The store's and the host's; what was not applied stays in the
    /// outbox, and applying it again changes nothing.
    pub async fn take_outbox(&self, aid: &ArtifactId) -> Result<clax_core::feedback::Touched> {
        let mut touched = clax_core::feedback::Touched::default();
        if self.state(aid).await? == Some(MoveState::Moving) {
            return Ok(touched);
        }
        loop {
            let ops = self.inner.outbox(aid, OPS_PER_CALL).await?;
            let Some(last) = ops.last().map(|o| o.seq) else {
                return Ok(touched);
            };
            let full = ops.len() == OPS_PER_CALL;
            let id = aid.clone();
            let (_, t) = self
                .store
                .call(move |st| st.apply_clax_ops_touched(&id, &ops))
                .await?;
            touched.merge(t);
            self.inner.outbox_taken(aid, last).await?;
            if !full {
                return Ok(touched);
            }
        }
    }

    /// What follows a write of moved artifact `aid`'s threads at its own
    /// store: at the instance, its outbox applied now
    /// ([`MovingThreads::take_outbox`]), with what that changed of agents'
    /// deliveries; on a clax's own server, the instance told
    /// ([`ThreadHost::wrote`]). A failure is logged: what was not applied
    /// stays in the outbox for the pass ([`pass`]).
    pub async fn after_write(&self, aid: &ArtifactId) -> clax_core::feedback::Touched {
        let done = match self.side {
            Side::Instance => self.take_outbox(aid).await,
            Side::Clax => self.inner.wrote(aid).await.map(|()| Default::default()),
        };
        done.unwrap_or_else(|e| {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a thread write's outbox was not taken at once");
            Default::default()
        })
    }

    /// Both ways at once for a moved artifact: what the instance queued
    /// for its store, then its store's outbox. The host calls it after a
    /// request reached the store and from its own timer; nothing for an
    /// artifact whose threads are here.
    ///
    /// # Errors
    /// As [`MovingThreads::hand_inbound`] and [`MovingThreads::take_outbox`].
    pub async fn settle(&self, aid: &ArtifactId) -> Result<()> {
        if self.inner.held_here()
            || self.side == Side::Clax
            || self.state(aid).await? != Some(MoveState::Moved)
        {
            return Ok(());
        }
        self.hand_inbound(aid).await?;
        self.take_outbox(aid).await.map(drop)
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

    /// Carries every re-filed thread's transfer not finished
    /// ([`clax_store::thread_transfer`]), oldest first, a batch of
    /// [`TRANSFERS_PER_CALL`] at a time; how many it carried. Nothing on a
    /// host whose store holds every artifact's threads (a re-filing there
    /// writes no transfer) or on a clax's own server.
    ///
    /// # Errors
    /// The store's and the host's: the transfer that failed, and those
    /// after it, stay for the next call or [`pass`], which resume them.
    pub async fn carry_transfers(&self) -> Result<usize> {
        if self.inner.held_here() || self.side == Side::Clax {
            return Ok(0);
        }
        let mut done = 0;
        loop {
            let tids = self
                .store
                .call(|st| st.thread_transfers_due(TRANSFERS_PER_CALL))
                .await?;
            let full = tids.len() == TRANSFERS_PER_CALL;
            for tid in &tids {
                self.carry(tid).await?;
                done += 1;
            }
            if !full {
                return Ok(done);
            }
        }
    }

    /// Carries thread `tid`'s transfer, alone on both its pages (no move
    /// of either runs meanwhile, and one begun finishes first), each step
    /// idempotent, so a transfer that stopped resumes here: its rows taken
    /// out where they are (the instance's store, or the page's own once its
    /// threads moved), made the new page's, taken in where the new page's
    /// threads are, the arrival marked, the parcel dropped, the transfer
    /// done. Before the rows leave a page's own store, what the instance
    /// queued for it is handed over and its outbox taken after, so nothing
    /// either way names the thread on the page it left once it arrived.
    ///
    /// # Errors
    /// The store's and the host's; the transfer stays, at the step it
    /// reached.
    pub async fn carry(&self, tid: &str) -> Result<()> {
        let _one = self.carrying.lock().await;
        let id = tid.to_string();
        let Some(t) = self.store.call(move |st| st.thread_transfer(&id)).await? else {
            return Ok(());
        };
        let mut pages = vec![t.from.clone(), t.to.clone()];
        pages.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        pages.dedup();
        let mut alone = Vec::new();
        for page in &pages {
            alone.push(self.lock_of(page).write_owned().await);
        }
        for page in &pages {
            if self.state(page).await? == Some(MoveState::Moving) {
                self.finish(page).await?;
            }
        }
        let from_there = self.state(&t.from).await? == Some(MoveState::Moved);
        let to_there = self.state(&t.to).await? == Some(MoveState::Moved);
        if !t.arrived {
            // A parcel the instance's store kept before the page's threads
            // moved is the one to carry.
            let xid = t.transfer_id.clone();
            let kept = self.store.call(move |st| st.thread_parcel(&xid)).await?;
            let parcel = match kept {
                Some(p) => Some(p),
                None if from_there => {
                    self.catch_up(&t.from).await?;
                    let step = CarryStep::TakeOut {
                        transfer_id: t.transfer_id.clone(),
                        thread_id: t.thread_id.clone(),
                    };
                    match self.inner.carry(&t.from, step).await? {
                        Carried::Parcel { parcel } => parcel.map(|p| *p),
                        Carried::Done => return Err(unexpected("a parcel")),
                    }
                }
                None => {
                    let (from, xid, id) =
                        (t.from.clone(), t.transfer_id.clone(), t.thread_id.clone());
                    self.store
                        .call(move |st| st.take_thread_out(&from, &xid, &id))
                        .await?
                }
            };
            let Some(mut parcel) = parcel else {
                // Deleted before it was taken out: nothing crosses.
                let id = t.thread_id.clone();
                return self
                    .store
                    .call(move |st| st.thread_transfer_done(&id))
                    .await;
            };
            if from_there {
                self.take_outbox(&t.from).await?;
            }
            t.rewrite.apply(&mut parcel)?;
            if to_there {
                self.catch_up(&t.to).await?;
                let step = CarryStep::TakeIn {
                    parcel: Box::new(parcel),
                };
                self.inner.carry(&t.to, step).await?;
            } else {
                let to = t.to.clone();
                self.store
                    .call(move |st| st.take_thread_in(&to, &parcel))
                    .await?;
            }
            let id = t.thread_id.clone();
            self.store.call(move |st| st.thread_arrived(&id)).await?;
        }
        if to_there {
            self.hand_inbound(&t.to).await?;
            self.take_outbox(&t.to).await?;
        }
        let xid = t.transfer_id.clone();
        self.store
            .call(move |st| st.drop_thread_parcel(&xid))
            .await?;
        if from_there {
            let step = CarryStep::DropParcel {
                transfer_id: t.transfer_id.clone(),
            };
            self.inner.carry(&t.from, step).await?;
        }
        let id = t.thread_id.clone();
        self.store
            .call(move |st| st.thread_transfer_done(&id))
            .await
    }

    /// Steps 2 to 4 of a begun move; the caller holds the artifact alone.
    /// Then the outbox its store wrote from the import on, which waited
    /// for the forget ([`MovingThreads::take_outbox`]): applied after the
    /// instance's own summaries, so the newer stand. A failure to take it
    /// is logged, and the outbox waits for the next write or settle.
    async fn finish(&self, aid: &ArtifactId) -> Result<()> {
        if self.state(aid).await? != Some(MoveState::Moving) {
            return Ok(());
        }
        let id = aid.clone();
        let rows = self.store.call(move |st| st.export_threads(&id)).await?;
        self.inner.import(aid, rows).await?;
        let id = aid.clone();
        self.store.call(move |st| st.forget_threads(&id)).await?;
        if let Err(e) = self.take_outbox(aid).await {
            tracing::warn!(artifact = aid.as_str(), error = %e, "a moved artifact's outbox was not taken after its move");
        }
        Ok(())
    }
}

/// One step of the pass over every artifact, as
/// [`crate::access_host::pass`] is for their access records: finishes up
/// to `limit` moves that stopped, hands the queued operations of up to
/// `limit` moved artifacts to their stores, carries up to `limit`
/// re-filed threads' transfers ([`MovingThreads::carry`]), and moves up
/// to `limit` artifacts whose threads have not moved, in ID order after the last
/// one it tried; each that fails or is refused is logged and left for a
/// later pass. `None` when nothing was owed, else how many it moved or
/// handed: 0 when every one failed, which [`next_pass`] does not want
/// again until [`PASS_RETRY`] after.
pub async fn pass(s: &crate::state::AppState, limit: usize) -> Option<usize> {
    pass_over(&s.threads, &s.store, limit).await
}

/// [`pass`] of `threads`, the instance's side over its store `store`.
pub async fn pass_over<H: ThreadHost>(
    threads: &MovingThreads<H>,
    store: &Arc<Store>,
    limit: usize,
) -> Option<usize> {
    if threads.inner.held_here() || threads.side == Side::Clax {
        return None;
    }
    let after = threads
        .after
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let due = match store
        .call(move |st| st.threads_due(after.as_deref(), limit))
        .await
    {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "the artifacts whose threads are to move were not read");
            return Some(0);
        }
    };
    if due.is_empty() {
        *threads.after.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *threads.failed_at.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return None;
    }
    let mut done = 0;
    for aid in &due.resumes {
        match clax_rt::sendable(threads.hold(aid)).await {
            Ok(_) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a stopped move of an artifact's threads did not finish")
            }
        }
    }
    for aid in &due.inbound {
        match clax_rt::sendable(threads.hand_inbound(aid)).await {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "a moved artifact's queued thread operations were not handed")
            }
        }
    }
    for tid in &due.transfers {
        match clax_rt::sendable(threads.carry(tid)).await {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(thread = tid.as_str(), error = %e, "a re-filed thread did not cross to its new page's store")
            }
        }
    }
    for aid in &due.moves {
        *threads.after.lock().unwrap_or_else(|e| e.into_inner()) = Some(aid.as_str().to_string());
        match clax_rt::sendable(threads.move_threads(aid)).await {
            Ok(()) => done += 1,
            Err(e) => {
                tracing::warn!(artifact = aid.as_str(), error = %e, "an artifact's threads did not move to its own store")
            }
        }
    }
    *threads.failed_at.lock().unwrap_or_else(|e| e.into_inner()) =
        (done == 0).then(|| store.now_utc());
    Some(done)
}

/// When the host's timer runs [`pass`] next, by the store's clock: at
/// once while [`clax_store::Store::threads_due`] lists anything (a stopped
/// move, a moved artifact's queued operations, an artifact to move), each
/// time it is asked, whatever an earlier pass found; [`PASS_RETRY`] after
/// a pass in which every one it tried failed; `None` while nothing is
/// owed, and on a side or host that moves nothing. A store that cannot be
/// read is asked again at once.
pub async fn next_pass(s: &crate::state::AppState) -> Option<chrono::DateTime<chrono::Utc>> {
    next_pass_over(&s.threads, &s.store).await
}

/// [`next_pass`] of `threads`, the instance's side over its store `store`.
pub async fn next_pass_over<H: ThreadHost>(
    threads: &MovingThreads<H>,
    store: &Arc<Store>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    if threads.inner.held_here() || threads.side == Side::Clax {
        return None;
    }
    let after = threads
        .after
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    // Nothing after the pass's place: the next starts from the first
    // artifact again, as `pass_over` does once it finds nothing.
    let owed = store
        .call(move |st| {
            let due = st.threads_due(after.as_deref(), 1)?;
            match (due.is_empty(), after) {
                (true, Some(_)) => Ok((!st.threads_due(None, 1)?.is_empty(), true)),
                (empty, _) => Ok((!empty, false)),
            }
        })
        .await;
    let now = store.now_utc();
    match owed {
        Ok((owed, wrapped)) => {
            if wrapped {
                *threads.after.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            let failed_at = *threads.failed_at.lock().unwrap_or_else(|e| e.into_inner());
            owed.then(|| failed_at.map_or(now, |at| at + PASS_RETRY))
        }
        Err(e) => {
            tracing::warn!(error = %e, "the artifacts whose threads are to move were not read");
            Some(now)
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests;
