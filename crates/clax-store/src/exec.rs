//! How [`Store`] runs its jobs, in one of two modes ([`Exec`]).
//!
//! The pool, which [`Store::open`] makes: the only write connection, lent
//! to one caller at a time in arrival order; a pool of `query_only` reader
//! connections; worker threads that run [`Store::call`] and
//! [`Store::call_bulk`] jobs from two bounded queues; and a background
//! checkpoint thread. See the `store` module doc for how they fit together.
//!
//! One connection, which [`Store::open_on`] makes from a connection its
//! host opened (a Durable Object's, through its own VFS, where there are no
//! threads): every job runs inline, on the caller's thread, on that
//! connection ([`Single`]).

use super::Store;
use clax_core::{CoreError, Result};
use rusqlite::Connection;
use std::cell::Cell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

/// How a [`Store`] runs its jobs.
// One per store, held for its life: the pool's size costs nothing.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Exec {
    /// The write connection, the readers and, from the first
    /// [`Store::call`], the worker and checkpoint threads.
    Pool {
        writer: Writer,
        readers: Readers,
        workers: OnceLock<Workers>,
    },
    /// One connection, every job inline on it.
    Single(Single),
}

impl Exec {
    /// The pool for the database at `path`, writing through `writer`.
    pub(crate) fn pool(writer: Connection, path: PathBuf) -> Exec {
        Exec::Pool {
            writer: Writer::new(writer),
            readers: Readers::new(path, reader_count()),
            workers: OnceLock::new(),
        }
    }

    /// Runs `f` in one read transaction on a connection that refuses
    /// writes, so every statement in `f` sees one snapshot. With `limited`,
    /// the pool interrupts a read still running after the read limit.
    pub(crate) fn read<T>(
        &self,
        limited: bool,
        f: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        match self {
            Exec::Pool { readers, .. } => readers.run(limited, f),
            Exec::Single(s) => s.read(f),
        }
    }

    /// Runs `f` with the write connection, after every write that arrived
    /// before it.
    pub(crate) fn write<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        match self {
            Exec::Pool { writer, .. } => writer.run(f),
            Exec::Single(s) => s.write(f),
        }
    }

    /// The jobs the one connection has run; 0 on a pool, which keeps no
    /// count.
    pub(crate) fn jobs_run(&self) -> u64 {
        match self {
            Exec::Pool { .. } => 0,
            Exec::Single(s) => s.jobs.load(Ordering::Relaxed),
        }
    }

    /// Sets the pool's read limit; `None` lifts it. One connection has
    /// none.
    pub(crate) fn set_read_limit(&self, limit: Option<Duration>) {
        if let Exec::Pool { readers, .. } = self {
            readers.set_limit(limit);
        }
    }

    /// Releases what SQLite caches (`PRAGMA shrink_memory`) on every reader
    /// not running a read and on the write connection, then runs one
    /// `PASSIVE` checkpoint on the write connection, in its turn. Returns
    /// the WAL's frames and how many the checkpoint copied (both -1 outside
    /// WAL mode). The background checkpoint thread's own connection is left
    /// as it is: it caches no more than the checkpoint needs.
    pub(crate) fn trim(&self) -> Result<(i64, i64)> {
        let checkpoint = |c: &mut Connection| -> Result<(i64, i64)> {
            c.execute_batch("PRAGMA shrink_memory")?;
            Ok(c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
                Ok((r.get(1)?, r.get(2)?))
            })?)
        };
        match self {
            Exec::Pool {
                writer, readers, ..
            } => {
                readers.shrink_idle()?;
                writer.run(checkpoint)
            }
            Exec::Single(s) => s.write(checkpoint),
        }
    }
}

// --- one connection --------------------------------------------------------

/// What a [`Single`] job is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Job {
    Read,
    Write,
}

impl Job {
    fn name(self) -> &'static str {
        match self {
            Job::Read => "read",
            Job::Write => "write",
        }
    }
}

/// One connection that every job runs on, inline on the caller's thread:
/// a read in one read transaction under `PRAGMA query_only`, a write as the
/// caller runs it (the store's [`Store::with_tx`] in an `IMMEDIATE`
/// transaction). Jobs from several threads take turns on the connection.
///
/// There is no read limit: no deadline is checked, since a Worker has no
/// monotonic clock in `std` and its host bounds a request's time itself.
/// Every job starting another on the same thread is refused with
/// [`CoreError::NestedJob`], where the pool runs a read inside a read and a
/// write inside a read (and panics on a write inside a write): the one
/// connection is busy with the outer job. An error, not a panic, since on
/// `wasm32` a panic aborts the instance.
pub(crate) struct Single {
    conn: Mutex<Connection>,
    /// The jobs run on it ([`Store::jobs_run`]).
    jobs: AtomicU64,
    /// The thread running a job on `conn`, and the job.
    running: Mutex<Option<(thread::ThreadId, Job)>>,
}

/// A job's hold on a [`Single`]'s connection; ends on drop, including while
/// a panic unwinds. A read transaction still open is rolled back and the
/// connection takes writes again.
struct Hold<'a> {
    single: &'a Single,
    conn: MutexGuard<'a, Connection>,
    job: Job,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        if self.job == Job::Read {
            if !self.conn.is_autocommit() {
                let _ = self.conn.execute_batch("ROLLBACK");
            }
            let _ = self.conn.execute_batch("PRAGMA query_only=OFF");
        }
        // Cleared while the connection is still held, so the next job's
        // mark is never overwritten.
        *lock(&self.single.running) = None;
    }
}

impl Single {
    pub(crate) fn new(conn: Connection) -> Single {
        Single {
            conn: Mutex::new(conn),
            jobs: AtomicU64::new(0),
            running: Mutex::new(None),
        }
    }

    /// The connection for a `job`, once no other thread's job holds it.
    ///
    /// # Errors
    /// [`CoreError::NestedJob`] when this thread is already running a job
    /// on it.
    fn hold(&self, job: Job) -> Result<Hold<'_>> {
        let me = thread::current().id();
        if let Some((t, outer)) = *lock(&self.running)
            && t == me
        {
            return Err(CoreError::NestedJob {
                outer: outer.name(),
                inner: job.name(),
            });
        }
        let conn = lock(&self.conn);
        self.jobs.fetch_add(1, Ordering::Relaxed);
        *lock(&self.running) = Some((me, job));
        Ok(Hold {
            single: self,
            conn,
            job,
        })
    }

    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let hold = self.hold(Job::Read)?;
        let c = &*hold.conn;
        let mut out = c
            .execute_batch("PRAGMA query_only=ON; BEGIN")
            .map_err(CoreError::from)
            .and_then(|()| f(c));
        if !c.is_autocommit() {
            let end = if out.is_ok() { "COMMIT" } else { "ROLLBACK" };
            if let Err(e) = c.execute_batch(end)
                && out.is_ok()
            {
                out = Err(e.into());
            }
        }
        drop(hold);
        out
    }

    fn write<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut hold = self.hold(Job::Write)?;
        f(&mut hold.conn)
    }
}

/// How long a connection waits for a lock another process holds (the CLI,
/// `doctor`, a second daemon) before failing with `SQLITE_BUSY`.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one read may run before it is interrupted and fails with
/// [`CoreError::ReadTimeout`].
pub const READ_LIMIT: Duration = Duration::from_secs(10);
/// WAL size, in pages, at which a commit checkpoints by itself. The
/// background checkpoint normally keeps the WAL well below it, so commits
/// rarely pay for a checkpoint; this bounds the WAL when they fall behind.
pub const AUTOCHECKPOINT_PAGES: u32 = 4000;
/// How often the background thread runs a `PASSIVE` checkpoint.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);
/// Most jobs queued or running at once in each lane ([`Store::call`],
/// [`Store::call_bulk`]); further calls wait (asynchronously, cancellably)
/// for a slot.
pub const QUEUE_CAPACITY: usize = 256;
/// How many interactive jobs may start, while a bulk job is waiting and
/// could start, before a free worker takes that bulk job instead.
pub const BULK_PASS: usize = 4;
/// Most reader connections, and the base count of worker threads.
pub const MAX_READERS: usize = 8;
/// Virtual-machine steps between two checks of a read's deadline.
const PROGRESS_STEPS: i32 = 10_000;

/// Reader connections and worker threads: the machine's cores, at least 2
/// and at most [`MAX_READERS`].
pub fn reader_count() -> usize {
    thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(2, MAX_READERS)
}

/// Statements each connection keeps prepared ([`Connection::prepare_cached`]):
/// room for every cached statement in the store, so a request's reads are
/// not parsed again because others pushed them out (rusqlite keeps 16).
const STATEMENT_CACHE: usize = 512;

/// Opens a connection with the settings every connection shares: a busy
/// timeout, foreign keys and a statement cache of [`STATEMENT_CACHE`].
fn open(path: &Path) -> Result<Connection> {
    let c = Connection::open(path)?;
    c.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    c.busy_timeout(BUSY_TIMEOUT)?;
    c.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(c)
}

/// The write connection: WAL mode and the autocheckpoint threshold.
///
/// Switching a new database to WAL needs an exclusive lock that SQLite does
/// not wait for under the busy timeout, so while another process holds a
/// lock (it is switching too, or migrating) the switch is retried briefly,
/// up to [`BUSY_TIMEOUT`].
pub(crate) fn open_writer(path: &Path) -> Result<Connection> {
    let c = open(path)?;
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        match c.execute_batch("PRAGMA journal_mode=WAL;") {
            Err(rusqlite::Error::SqliteFailure(f, _))
                if f.code == rusqlite::ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            r => break r?,
        }
    }
    c.execute_batch(&format!(
        "PRAGMA wal_autocheckpoint={AUTOCHECKPOINT_PAGES};"
    ))?;
    Ok(c)
}

/// A connection that refuses every write (`PRAGMA query_only`).
fn open_reader(path: &Path) -> Result<Connection> {
    let c = open(path)?;
    c.execute_batch("PRAGMA query_only=ON;")?;
    Ok(c)
}

/// Milliseconds since a fixed process-wide instant, never 0 (0 means "no
/// deadline" in [`Reader::deadline`]).
fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

// --- the writer ------------------------------------------------------------

thread_local! {
    static ON_WRITER: Cell<bool> = const { Cell::new(false) };
}

/// The write connection while no caller holds it, and the ticket counters
/// that order the callers.
struct Slot {
    conn: Option<Connection>,
    /// The ticket the next caller to arrive takes.
    next: u64,
    /// The ticket whose holder may take the connection.
    serving: u64,
}

/// The only write connection, lent to one caller at a time in arrival
/// order. Each caller takes a ticket, waits for its turn, and runs its job
/// on its own thread with the connection; the connection moves between
/// threads, never a borrow.
pub(crate) struct Writer {
    slot: Mutex<Slot>,
    turn: Condvar,
}

/// A caller's turn with the write connection; ends on drop, including
/// while a panic unwinds, handing the connection to the next ticket.
struct Turn<'a> {
    writer: &'a Writer,
    conn: Option<Connection>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        ON_WRITER.with(|w| w.set(false));
        let mut slot = self.writer.lock();
        slot.conn = self.conn.take();
        slot.serving += 1;
        drop(slot);
        self.writer.turn.notify_all();
    }
}

impl Writer {
    /// Holds `conn` until the store drops.
    pub(crate) fn new(conn: Connection) -> Writer {
        Writer {
            slot: Mutex::new(Slot {
                conn: Some(conn),
                next: 0,
                serving: 0,
            }),
            turn: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slot> {
        lock(&self.slot)
    }

    /// Runs `f` with the write connection, after every caller that arrived
    /// before this one has finished, and returns its result. Blocks the
    /// calling thread until its turn; `f` runs on the calling thread, so a
    /// panic in `f` unwinds there, and the connection passes to the next
    /// caller either way. On a worker thread, the call counts as a write for
    /// the whole wait and run (see [`Workers`]).
    pub(crate) fn run<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        assert!(
            !ON_WRITER.with(Cell::get),
            "a write job may not start another write job"
        );
        let _lane = WriteLane::enter()?;
        let mut slot = self.lock();
        let ticket = slot.next;
        slot.next += 1;
        while slot.serving != ticket {
            slot = self.turn.wait(slot).unwrap_or_else(PoisonError::into_inner);
        }
        let conn = slot
            .conn
            .take()
            .expect("the connection is back between turns");
        drop(slot);
        let mut turn = Turn {
            writer: self,
            conn: Some(conn),
        };
        ON_WRITER.with(|w| w.set(true));
        f(turn.conn.as_mut().expect("a turn holds the connection"))
    }
}

// --- the readers -----------------------------------------------------------

struct Reader {
    conn: Connection,
    /// When the running read must stop ([`now_ms`]), or 0 for no deadline.
    deadline: Arc<AtomicU64>,
}

#[derive(Default)]
struct Idle {
    readers: Vec<Reader>,
    opened: usize,
}

/// Up to `max` `query_only` connections, opened on first use.
pub(crate) struct Readers {
    path: PathBuf,
    max: usize,
    /// The read limit in milliseconds; 0 for none.
    limit_ms: AtomicU64,
    idle: Mutex<Idle>,
    freed: Condvar,
}

/// A checked-out reader, returned to the pool on drop. A read transaction
/// still open (the read panicked) is rolled back first.
struct Lease<'a> {
    pool: &'a Readers,
    reader: Option<Reader>,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(r) = self.reader.take() {
            r.deadline.store(0, Ordering::Relaxed);
            if !r.conn.is_autocommit() {
                let _ = r.conn.execute_batch("ROLLBACK");
            }
            lock(&self.pool.idle).readers.push(r);
            self.pool.freed.notify_one();
        }
    }
}

/// `m`'s lock. No lock in this module is held across caller code, so a
/// poisoned lock still guards consistent state.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Readers {
    pub(crate) fn new(path: PathBuf, max: usize) -> Readers {
        Readers {
            path,
            max,
            limit_ms: AtomicU64::new(READ_LIMIT.as_millis() as u64),
            idle: Mutex::new(Idle::default()),
            freed: Condvar::new(),
        }
    }

    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn max(&self) -> usize {
        self.max
    }

    /// Sets the read limit; `None` lifts it.
    pub(crate) fn set_limit(&self, limit: Option<Duration>) {
        let ms = limit.map_or(0, |l| (l.as_millis() as u64).max(1));
        self.limit_ms.store(ms, Ordering::Relaxed);
    }

    /// An idle reader, opening one when none is idle and fewer than `max`
    /// are open, else waiting for one to come back.
    fn lease(&self) -> Result<Lease<'_>> {
        let mut idle = lock(&self.idle);
        loop {
            if let Some(r) = idle.readers.pop() {
                return Ok(Lease {
                    pool: self,
                    reader: Some(r),
                });
            }
            if idle.opened < self.max {
                idle.opened += 1;
                drop(idle);
                return match self.open_one() {
                    Ok(r) => Ok(Lease {
                        pool: self,
                        reader: Some(r),
                    }),
                    Err(e) => {
                        lock(&self.idle).opened -= 1;
                        self.freed.notify_one();
                        Err(e)
                    }
                };
            }
            idle = self
                .freed
                .wait(idle)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Runs `PRAGMA shrink_memory` on every reader not leased. They are
    /// taken out of the pool meanwhile, so a read that wants one waits for
    /// them to come back.
    fn shrink_idle(&self) -> Result<()> {
        let taken = std::mem::take(&mut lock(&self.idle).readers);
        let out = taken
            .iter()
            .try_for_each(|r| r.conn.execute_batch("PRAGMA shrink_memory"));
        lock(&self.idle).readers.extend(taken);
        self.freed.notify_all();
        Ok(out?)
    }

    fn open_one(&self) -> Result<Reader> {
        let conn = open_reader(&self.path)?;
        let deadline = Arc::new(AtomicU64::new(0));
        let d = deadline.clone();
        conn.progress_handler(
            PROGRESS_STEPS,
            Some(move || {
                let at = d.load(Ordering::Relaxed);
                at != 0 && now_ms() > at
            }),
        )?;
        Ok(Reader { conn, deadline })
    }

    /// Runs `f` on a reader, in one read transaction, so every statement in
    /// `f` sees the same snapshot of the database. With `limited`, a read
    /// still running after the read limit is interrupted and the call fails
    /// with [`CoreError::ReadTimeout`].
    ///
    /// # Panics
    /// When called inside a write job: the write holds the connection that
    /// sees its own uncommitted rows, and a reader would not.
    pub(crate) fn run<T>(
        &self,
        limited: bool,
        f: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<T> {
        assert!(
            !ON_WRITER.with(Cell::get),
            "a write job may not read through a reader connection"
        );
        let lease = self.lease()?;
        let r = lease.reader.as_ref().expect("a lease holds a reader");
        let limit = self.limit_ms.load(Ordering::Relaxed);
        if limited && limit != 0 {
            r.deadline.store(now_ms() + limit, Ordering::Relaxed);
        }
        let mut out = r
            .conn
            .execute_batch("BEGIN")
            .map_err(CoreError::from)
            .and_then(|()| f(&r.conn));
        let deadline = r.deadline.swap(0, Ordering::Relaxed);
        let timed_out = deadline != 0 && now_ms() > deadline;
        // An interrupted statement may already have ended the transaction.
        if !r.conn.is_autocommit() {
            let end = if out.is_ok() { "COMMIT" } else { "ROLLBACK" };
            if let Err(e) = r.conn.execute_batch(end)
                && out.is_ok()
            {
                out = Err(e.into());
            }
        }
        drop(lease);
        out.map_err(|e| match e {
            CoreError::Db(rusqlite::Error::SqliteFailure(f, _))
                if timed_out && f.code == rusqlite::ErrorCode::OperationInterrupted =>
            {
                CoreError::ReadTimeout
            }
            e => e,
        })
    }
}

// --- the workers -----------------------------------------------------------

type Task = Box<dyn FnOnce() + Send>;

/// How long a worker beyond the base count waits idle before it exits.
const SPARE_IDLE: Duration = Duration::from_secs(30);

/// Which queue a job waits in (see [`Workers`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lane {
    Interactive,
    Bulk,
}

#[derive(Default)]
struct Queue {
    /// Interactive jobs, in arrival order.
    tasks: VecDeque<Task>,
    /// Bulk jobs, in arrival order.
    bulk: VecDeque<Task>,
    /// Bulk jobs running.
    bulk_running: usize,
    /// Interactive jobs started since a bulk job last started, while one
    /// was waiting and could start.
    passed: usize,
    closed: bool,
    /// Worker threads running.
    threads: usize,
    /// Of those, the ones inside a write: waiting for the write turn or
    /// holding it, or waiting for an artifact's content lock, which a write
    /// holds until its transaction ends ([`WriteLane::waiting`]).
    writing: usize,
    /// Names the next worker thread.
    spawned: usize,
}

impl Queue {
    fn is_empty(&self) -> bool {
        self.tasks.is_empty() && self.bulk.is_empty()
    }

    /// The job a free worker starts next, and its lane: an interactive job
    /// first, unless none is waiting or [`BULK_PASS`] have started past a
    /// bulk job that could; a bulk job only while fewer than `bulk_cap` run.
    fn next(&mut self, bulk_cap: usize) -> Option<(Task, Lane)> {
        let bulk_ready = !self.bulk.is_empty() && self.bulk_running < bulk_cap;
        if bulk_ready && (self.tasks.is_empty() || self.passed >= BULK_PASS) {
            self.passed = 0;
            self.bulk_running += 1;
            return self.bulk.pop_front().map(|t| (t, Lane::Bulk));
        }
        let t = self.tasks.pop_front()?;
        if bulk_ready {
            self.passed += 1;
        }
        Some((t, Lane::Interactive))
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    /// Workers that are kept free of writes, so reads always have them.
    base: usize,
    /// Most bulk jobs running at once: one fewer than `base`, at least one.
    bulk_cap: usize,
    handles: Mutex<Vec<thread::JoinHandle<()>>>,
}

thread_local! {
    /// The pool a worker thread belongs to.
    static WORKER: std::cell::RefCell<Option<Arc<Shared>>> =
        const { std::cell::RefCell::new(None) };
}

impl Shared {
    /// Starts one more worker thread; `q` is this pool's locked queue.
    fn spawn_worker(self: &Arc<Self>, q: &mut Queue) -> Result<()> {
        let shared = self.clone();
        let h = thread::Builder::new()
            .name(format!("clax-db-{}", q.spawned))
            .spawn(move || work(shared))?;
        q.spawned += 1;
        q.threads += 1;
        let mut handles = lock(&self.handles);
        handles.retain(|h| !h.is_finished());
        handles.push(h);
        Ok(())
    }
}

/// A worker thread's stay inside a write. While it lasts the thread counts
/// as writing, and the pool starts another worker if fewer than its base
/// count would otherwise be free, so jobs waiting on the writer never hold
/// every worker and reads keep running behind a slow write.
pub(crate) struct WriteLane(Option<Arc<Shared>>);

impl WriteLane {
    /// The calling thread's wait for something only another write's end
    /// releases (an artifact's content lock, held from its content write to
    /// the end of the transaction recording it), counted as writing until
    /// dropped. Off a worker thread, or when no worker can be started,
    /// nothing is counted.
    pub(crate) fn waiting() -> WriteLane {
        WriteLane::enter().unwrap_or(WriteLane(None))
    }

    fn enter() -> Result<WriteLane> {
        let Some(shared) = WORKER.with(|w| w.borrow().clone()) else {
            return Ok(WriteLane(None));
        };
        let mut q = lock(&shared.queue);
        q.writing += 1;
        if !q.closed
            && q.threads - q.writing < shared.base
            && let Err(e) = shared.spawn_worker(&mut q)
        {
            q.writing -= 1;
            return Err(e);
        }
        drop(q);
        Ok(WriteLane(Some(shared)))
    }
}

impl Drop for WriteLane {
    fn drop(&mut self) {
        if let Some(shared) = &self.0 {
            lock(&shared.queue).writing -= 1;
        }
    }
}

/// Worker threads taking jobs from two queues, each in FIFO order, plus the
/// background checkpoint thread. Interactive jobs ([`Store::call`]) start
/// first; bulk jobs ([`Store::call_bulk`]) start when no interactive job
/// waits, or after [`BULK_PASS`] interactive ones went first, and at most
/// one fewer than `base` (at least one) run at once, so a worker is free
/// for interactive jobs however many bulk jobs wait. `base` workers start
/// with the pool; a job that writes may add more (see [`WriteLane`]), and an
/// extra worker idle for [`SPARE_IDLE`] exits. Started on the first call;
/// stopped by [`Store::shutdown`], or when the store drops.
// Unused on wasm32, where `Store::call` never leaves the calling thread.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) struct Workers {
    shared: Arc<Shared>,
    /// Interactive slots.
    slots: Arc<tokio::sync::Semaphore>,
    /// Bulk slots.
    bulk_slots: Arc<tokio::sync::Semaphore>,
    stop_checkpoints: Mutex<Option<mpsc::Sender<()>>>,
    checkpointer: Mutex<Option<thread::JoinHandle<()>>>,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl Workers {
    pub(crate) fn start(base: usize, db: &Path) -> Result<Workers> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            ready: Condvar::new(),
            base,
            bulk_cap: base.saturating_sub(1).max(1),
            handles: Mutex::new(Vec::new()),
        });
        let (stop, stopped) = mpsc::channel();
        let path = db.to_path_buf();
        let checkpointer = thread::Builder::new()
            .name("clax-db-checkpoint".into())
            .spawn(move || checkpoints(&path, &stopped))?;
        let workers = Workers {
            shared,
            slots: Arc::new(tokio::sync::Semaphore::new(QUEUE_CAPACITY)),
            bulk_slots: Arc::new(tokio::sync::Semaphore::new(QUEUE_CAPACITY)),
            stop_checkpoints: Mutex::new(Some(stop)),
            checkpointer: Mutex::new(Some(checkpointer)),
        };
        {
            let mut q = lock(&workers.shared.queue);
            for _ in 0..base {
                // On failure, dropping `workers` stops what started.
                workers.shared.spawn_worker(&mut q)?;
            }
        }
        Ok(workers)
    }

    /// Queues `task` in `lane`; false once the pool is closed.
    fn push(&self, lane: Lane, task: Task) -> bool {
        let mut q = lock(&self.shared.queue);
        if q.closed {
            return false;
        }
        match lane {
            Lane::Interactive => q.tasks.push_back(task),
            Lane::Bulk => q.bulk.push_back(task),
        }
        drop(q);
        self.shared.ready.notify_one();
        true
    }

    /// Refuses further jobs and stops the checkpoint thread; queued jobs
    /// still run.
    fn close(&self) {
        lock(&self.shared.queue).closed = true;
        self.shared.ready.notify_all();
        lock(&self.stop_checkpoints).take();
    }

    /// Waits for the checkpoint thread to stop.
    fn join_checkpointer(&self) {
        if let Some(h) = lock(&self.checkpointer).take() {
            let _ = h.join();
        }
    }

    /// Closes the pool, then waits for every queued job to finish and every
    /// thread to exit.
    fn drain(&self) {
        self.close();
        self.join_checkpointer();
        let me = thread::current().id();
        loop {
            let handles = std::mem::take(&mut *lock(&self.shared.handles));
            if handles.is_empty() {
                break;
            }
            for h in handles {
                if h.thread().id() != me {
                    let _ = h.join();
                }
            }
        }
    }
}

impl Drop for Workers {
    /// Closes the pool and joins the checkpoint thread. The workers exit on
    /// their own once the queue is empty; they are not joined here, since
    /// the last reference to the store may be dropped on one of them.
    fn drop(&mut self) {
        self.close();
        self.join_checkpointer();
    }
}

fn work(shared: Arc<Shared>) {
    WORKER.with(|w| *w.borrow_mut() = Some(shared.clone()));
    loop {
        let (task, lane) = {
            let mut q = lock(&shared.queue);
            loop {
                if let Some(next) = q.next(shared.bulk_cap) {
                    break next;
                }
                if q.closed && q.is_empty() {
                    q.threads -= 1;
                    drop(q);
                    // A worker that waited while bulk jobs were held back
                    // at the cap sees the queue empty now, and exits too.
                    shared.ready.notify_all();
                    return;
                }
                let spare = q.threads - q.writing > shared.base;
                if !spare {
                    q = shared.ready.wait(q).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let (next, waited) = shared
                    .ready
                    .wait_timeout(q, SPARE_IDLE)
                    .unwrap_or_else(PoisonError::into_inner);
                q = next;
                if waited.timed_out() && q.is_empty() && q.threads - q.writing > shared.base {
                    q.threads -= 1;
                    return;
                }
            }
        };
        task();
        if lane == Lane::Bulk {
            let mut q = lock(&shared.queue);
            q.bulk_running -= 1;
            let held_back = !q.bulk.is_empty();
            drop(q);
            // A bulk job held back at the cap may start now, on any idle
            // worker.
            if held_back {
                shared.ready.notify_one();
            }
        }
    }
}

/// Runs a `PASSIVE` checkpoint every [`CHECKPOINT_INTERVAL`] on its own
/// `query_only` connection (a checkpoint copies committed pages into the
/// database file; it changes no content), until `stop` closes.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn checkpoints(db: &Path, stop: &mpsc::Receiver<()>) {
    let conn = match open_reader(db) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "background checkpoints are off");
            return;
        }
    };
    while let Err(mpsc::RecvTimeoutError::Timeout) = stop.recv_timeout(CHECKPOINT_INTERVAL) {
        if let Err(e) = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(())) {
            tracing::warn!(error = %e, "background checkpoint failed");
        }
    }
}

impl Store {
    /// Runs `f` on one of the store's worker threads and returns its result,
    /// in the interactive lane: ahead of bulk jobs (see [`Workers`]).
    ///
    /// At most [`QUEUE_CAPACITY`] calls are queued or running in each lane; a
    /// further call waits for a slot without holding a thread. Jobs of a lane
    /// start in the order they were queued. A job whose caller has gone (its
    /// future was dropped, as a request timeout does) before a worker reaches
    /// it is skipped; once started, it runs to completion. A panic in `f` is
    /// logged and returned as [`CoreError::TaskFailed`], as is a call after
    /// [`Store::shutdown`] or one whose worker thread could not start.
    ///
    /// On one connection ([`Store::open_on`]) `f` runs at once, inline on
    /// the caller's thread, with no queue; a panic and a call after
    /// shutdown fail the same way.
    pub async fn call<T, F>(self: &Arc<Self>, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        self.call_in(Lane::Interactive, f).await
    }

    /// [`Store::call`] in the bulk lane, for reads whose cost grows with the
    /// whole home (the gallery's list and attention, the inbox list): they
    /// start after waiting interactive jobs (at least one in [`BULK_PASS`] +
    /// 1 starts while both wait), and never take every worker. On one
    /// connection it runs inline as [`Store::call`] does.
    pub async fn call_bulk<T, F>(self: &Arc<Self>, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        self.call_in(Lane::Bulk, f).await
    }

    /// [`Store::call`] for a job written against the store's `async`
    /// methods (the twins of every method that does content I/O; see the
    /// store module's Content): `f` makes the job's future from the store.
    ///
    /// - On the pool the future runs as a [`Store::call`] job, in the
    ///   interactive lane on a worker thread, driven there as a
    ///   synchronous method drives its twin ([`Store::block_on`]): the
    ///   same threads, queue and waits as `call` with the synchronous
    ///   methods, so content I/O never stalls the caller's runtime.
    /// - On one connection ([`Store::open_on`]), and so always on
    ///   `wasm32`, and on a content store that needs an executor
    ///   ([`clax_core::content::ContentStore::needs_executor`]) whatever the
    ///   connections, the future is awaited inline on the caller's task, so
    ///   content I/O that needs an executor (a Durable Object's JavaScript
    ///   promises) completes, where a synchronous method would fail with
    ///   [`CoreError::WouldBlock`]. Dropping the returned future drops the
    ///   job wherever it is.
    ///
    /// A panic in the job and a call after [`Store::shutdown`] fail with
    /// [`CoreError::TaskFailed`], as with `call`.
    pub async fn call_async<T, F, Fut>(self: &Arc<Self>, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<Store>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T>> + 'static,
    {
        if self.shut_down.load(Ordering::SeqCst) {
            return Err(CoreError::TaskFailed);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.exec, Exec::Pool { .. }) && !self.content.needs_executor() {
            let store = Arc::clone(self);
            return self
                .call_on_worker(Lane::Interactive, move |st| st.block_on(f(store)))
                .await;
        }
        let store = Arc::clone(self);
        let job = AssertUnwindSafe(async move { f(store).await });
        match futures_util::FutureExt::catch_unwind(job).await {
            Ok(out) => out,
            Err(panic) => {
                task_panicked(&*panic);
                Err(CoreError::TaskFailed)
            }
        }
    }

    async fn call_in<T, F>(self: &Arc<Self>, lane: Lane, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        if self.shut_down.load(Ordering::SeqCst) {
            return Err(CoreError::TaskFailed);
        }
        // On wasm32 the store is not `Send` (its content store need not be),
        // so no job can move to a worker thread: every call runs inline.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = lane;
            run_inline(self, f)
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.call_on_worker(lane, f).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn call_on_worker<T, F>(self: &Arc<Self>, lane: Lane, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        let (readers, workers) = match &self.exec {
            Exec::Pool {
                readers, workers, ..
            } => (readers, workers),
            Exec::Single(_) => return run_inline(self, f),
        };
        let workers = match workers.get() {
            Some(w) => w,
            None => {
                let w = Workers::start(readers.max(), &self.home.db_path())?;
                // A concurrent first call may have won; its pool is kept.
                let _ = workers.set(w);
                workers.get().expect("set above")
            }
        };
        let slots = match lane {
            Lane::Interactive => &workers.slots,
            Lane::Bulk => &workers.bulk_slots,
        };
        let permit = slots
            .clone()
            .acquire_owned()
            .await
            .expect("the slots are never closed");
        let (tx, rx) = tokio::sync::oneshot::channel();
        let store = Arc::clone(self);
        let queued = workers.push(
            lane,
            Box::new(move || {
                let _permit = permit;
                if tx.is_closed() {
                    return;
                }
                let out = catch_unwind(AssertUnwindSafe(|| f(&store)));
                let _ = tx.send(out);
            }),
        );
        if !queued {
            return Err(CoreError::TaskFailed);
        }
        match rx.await {
            Ok(Ok(out)) => out,
            Ok(Err(panic)) => {
                task_panicked(&*panic);
                Err(CoreError::TaskFailed)
            }
            Err(_) => Err(CoreError::TaskFailed),
        }
    }

    /// Drains the store: further [`Store::call`]s fail with
    /// [`CoreError::TaskFailed`], every call already queued runs, and the
    /// worker and checkpoint threads are joined. A write in progress, which
    /// runs on a worker, has finished when this returns. Blocks; must not be
    /// called from inside a [`Store::call`] job. On one connection, where
    /// calls run inline, it only refuses further calls.
    pub fn shutdown(&self) {
        self.shut_down.store(true, Ordering::SeqCst);
        if let Exec::Pool { workers, .. } = &self.exec
            && let Some(w) = workers.get()
        {
            w.drain();
        }
    }
}

/// Logs the panic a store job ended in.
/// Runs `f` on the calling thread, a panic in it returned as
/// [`CoreError::TaskFailed`].
fn run_inline<T>(store: &Store, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(|| f(store))).unwrap_or_else(|panic| {
        task_panicked(&*panic);
        Err(CoreError::TaskFailed)
    })
}

fn task_panicked(panic: &(dyn std::any::Any + Send)) {
    let msg = panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    tracing::error!(panic = %msg, "store task panicked");
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::test_util::{pool_store as store, single_store};
    use std::sync::Barrier;
    use std::sync::atomic::AtomicBool;

    const INSERT_VIEWER: &str = "INSERT INTO viewers (id, public_id, display_name, created_at)
         VALUES ('v1', 'u_00000000000000000000001', 'Ana', '2026-01-01T00:00:00.000Z')";

    fn readers(st: &Store) -> &Readers {
        match &st.exec {
            Exec::Pool { readers, .. } => readers,
            Exec::Single(_) => panic!("a pool store"),
        }
    }

    fn workers(st: &Store) -> Option<&Workers> {
        match &st.exec {
            Exec::Pool { workers, .. } => workers.get(),
            Exec::Single(_) => panic!("a pool store"),
        }
    }

    /// How many write tickets the writer has handed out: one per caller
    /// that has arrived, whether it has had its turn or still waits.
    fn tickets(st: &Store) -> u64 {
        match &st.exec {
            Exec::Pool { writer, .. } => writer.lock().next,
            Exec::Single(_) => panic!("a pool store"),
        }
    }

    fn viewers(st: &Store) -> i64 {
        st.with_read(|c| Ok(c.query_row("SELECT COUNT(*) FROM viewers", [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn sqlite_gives_each_connection_its_own_page_cache() {
        // Built per .cargo/config.toml: a shared page cache would serialise
        // the readers on one global mutex.
        let (_d, st) = store();
        let opts: Vec<String> = st
            .with_read(|c| {
                let mut stmt = c.prepare("PRAGMA compile_options")?;
                Ok(stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .unwrap();
        assert!(
            !opts.iter().any(|o| o == "ENABLE_MEMORY_MANAGEMENT"),
            "{opts:?}"
        );
        assert!(opts.iter().any(|o| o == "DEFAULT_MEMSTATUS=0"), "{opts:?}");
    }

    #[test]
    fn readers_refuse_writes() {
        let (_d, st) = store();
        let e = st
            .with_read(|c| Ok(c.execute(INSERT_VIEWER, [])?))
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Db(rusqlite::Error::SqliteFailure(f, _)) if f.code == rusqlite::ErrorCode::ReadOnly),
            "{e:?}"
        );
        assert_eq!(viewers(&st), 0);
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn a_read_past_the_limit_is_interrupted() {
        let (_d, st) = store();
        st.set_read_limit(Duration::from_millis(100));
        let forever = "WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM r) SELECT COUNT(*) FROM r";
        let e = st
            .with_read(|c| Ok(c.query_row(forever, [], |r| r.get::<_, i64>(0))?))
            .unwrap_err();
        assert!(matches!(e, CoreError::ReadTimeout), "{e:?}");
        // The reader is usable again, and integrity checks have no limit.
        assert_eq!(viewers(&st), 0);
        assert_eq!(st.integrity_check().unwrap(), "ok");
    }

    #[test]
    fn reads_run_while_a_write_is_in_progress() {
        let (_d, st) = store();
        let inside = Barrier::new(2);
        let release = Barrier::new(2);
        thread::scope(|s| {
            s.spawn(|| {
                st.with_tx(|tx| {
                    tx.execute(INSERT_VIEWER, [])?;
                    inside.wait();
                    release.wait();
                    Ok(())
                })
                .unwrap();
            });
            inside.wait();
            // The write is open and uncommitted: a read neither waits for it
            // nor sees it.
            assert_eq!(viewers(&st), 0);
            release.wait();
        });
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn writes_run_one_at_a_time_in_arrival_order() {
        let (_d, st) = store();
        let order = Mutex::new(Vec::new());
        let running = std::sync::atomic::AtomicUsize::new(0);
        let overlapped = AtomicBool::new(false);
        let first_in = Barrier::new(2);
        let release = Barrier::new(2);
        let job = |i: usize| {
            if running.fetch_add(1, Ordering::SeqCst) != 0 {
                overlapped.store(true, Ordering::SeqCst);
            }
            order.lock().unwrap().push(i);
            running.fetch_sub(1, Ordering::SeqCst);
        };
        thread::scope(|s| {
            s.spawn(|| {
                st.with_tx(|_| {
                    first_in.wait();
                    release.wait();
                    job(0);
                    Ok(())
                })
                .unwrap();
            });
            first_in.wait();
            for i in 1..=5 {
                let (st, job) = (&st, &job);
                s.spawn(move || {
                    st.with_tx(|_| {
                        job(i);
                        Ok(())
                    })
                    .unwrap();
                });
                // Each caller holds its ticket before the next one comes.
                crate::test_util::wait_until(&format!("caller {i} in the write queue"), || {
                    tickets(st) == i as u64 + 1
                });
            }
            release.wait();
        });
        assert_eq!(*order.lock().unwrap(), vec![0, 1, 2, 3, 4, 5]);
        assert!(!overlapped.load(Ordering::SeqCst));
    }

    #[test]
    #[should_panic(expected = "may not start another write job")]
    fn a_write_inside_a_write_is_refused() {
        let (_d, st) = store();
        let _ = st.with_tx(|_| st.with_write(|_| Ok(())));
    }

    #[test]
    fn one_read_sees_one_snapshot() {
        let (_d, st) = store();
        let (before, after) = st
            .with_read(|c| {
                let count = || -> Result<i64> {
                    Ok(c.query_row("SELECT COUNT(*) FROM viewers", [], |r| r.get(0))?)
                };
                let before = count()?;
                // A write commits between the read's two statements.
                st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?))?;
                Ok((before, count()?))
            })
            .unwrap();
        assert_eq!((before, after), (0, 0));
        assert_eq!(viewers(&st), 1, "a later read sees the write");
    }

    #[test]
    fn a_panicking_read_leaves_no_open_transaction() {
        let (_d, st) = store();
        for _ in 0..readers(&st).max() {
            let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
                st.with_read(|c| -> Result<()> {
                    c.query_row("SELECT COUNT(*) FROM viewers", [], |r| r.get::<_, i64>(0))?;
                    panic!("boom")
                })
            }));
            assert!(r.is_err());
        }
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        // Every reader was handed back with its snapshot released.
        for _ in 0..readers(&st).max() {
            assert_eq!(viewers(&st), 1);
        }
    }

    #[test]
    #[should_panic(expected = "may not read through a reader connection")]
    fn a_read_inside_a_write_is_refused() {
        let (_d, st) = store();
        let _ = st.with_tx(|_| st.with_read(|_| Ok(())));
    }

    #[test]
    fn a_lifted_read_limit_lets_a_long_read_finish() {
        let (_d, st) = store();
        st.set_read_limit(Duration::from_millis(1));
        st.lift_read_limit();
        let long = "WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM r WHERE x < 2000000) SELECT COUNT(*) FROM r";
        let n = st
            .with_read(|c| Ok(c.query_row(long, [], |r| r.get::<_, i64>(0))?))
            .unwrap();
        assert_eq!(n, 2_000_000);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reads_keep_running_while_writes_wait_on_a_lock() {
        let (_d, st) = store();
        crate::test_util::patient_writer(&st);
        let st = Arc::new(st);
        // Another process holds the write lock, so the first write waits on
        // it (busy timeout) and the rest wait for their turn.
        let other = Connection::open(st.home().db_path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let n = readers(&st).max() + 2;
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let writes: Vec<_> = (0..n)
            .map(|i| {
                let (st, started) = (st.clone(), started.clone());
                tokio::spawn(async move {
                    st.call(move |s| {
                        started.fetch_add(1, Ordering::SeqCst);
                        s.with_tx(|tx| {
                            Ok(tx.execute(
                                "INSERT INTO viewers (id, public_id, display_name, created_at)
                                 VALUES (?1, ?2, 'Ana', '2026-01-01T00:00:00.000Z')",
                                rusqlite::params![format!("v{i}"), format!("u_{i:023}")],
                            )?)
                        })
                    })
                    .await
                })
            })
            .collect();
        // More writes than base workers all start: waiting writes do not
        // hold the workers reads need. The lock is held until the read is
        // answered, so the read runs beside them.
        crate::test_util::until(
            "every write started (waiting writes hold no worker reads need)",
            || started.load(Ordering::SeqCst) == n,
        )
        .await;
        let read = crate::test_util::within(
            "the read behind the waiting writes",
            st.call(|s| s.integrity_check()),
        )
        .await;
        assert_eq!(read.unwrap(), "ok");
        other.execute_batch("COMMIT").unwrap();
        for w in writes {
            w.await.unwrap().unwrap();
        }
        assert_eq!(viewers(&st), n as i64);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_drains_queued_calls_and_refuses_new_ones() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let go = Arc::new((Mutex::new(false), Condvar::new()));
        let n = readers(&st).max() * 3;
        let calls: Vec<_> = (0..n)
            .map(|_| {
                let (st, started, done, go) =
                    (st.clone(), started.clone(), done.clone(), go.clone());
                tokio::spawn(async move {
                    st.call(move |s| {
                        started.fetch_add(1, Ordering::SeqCst);
                        let (open, opened) = &*go;
                        let mut g = lock(open);
                        while !*g {
                            g = opened.wait(g).unwrap_or_else(PoisonError::into_inner);
                        }
                        drop(g);
                        done.fetch_add(1, Ordering::SeqCst);
                        s.integrity_check()
                    })
                    .await
                })
            })
            .collect();
        // Every call is in the queue or running before the drain starts;
        // none finishes before `go`. A call holds its slot a moment before
        // it is queued, and a drain that closes the pool in that moment
        // refuses it, so the slots taken do not say every call is queued.
        let queued = || {
            workers(&st).map_or(0, |w| lock(&w.shared.queue).tasks.len())
                + started.load(Ordering::SeqCst)
        };
        crate::test_util::until("every call queued", || queued() == n).await;
        // A thread of its own, not tokio's blocking pool: a shutdown that
        // hangs fails this test instead of hanging the runtime's exit.
        let (drained_tx, drained) = tokio::sync::oneshot::channel();
        let s = st.clone();
        thread::spawn(move || {
            s.shutdown();
            let _ = drained_tx.send(());
        });
        // The pool closes while every call still waits for `go`.
        crate::test_util::until("the pool closed", || {
            lock(&workers(&st).unwrap().shared.queue).closed
        })
        .await;
        let (open, opened) = &*go;
        *lock(open) = true;
        opened.notify_all();
        crate::test_util::within("the shutdown's return", drained)
            .await
            .unwrap();
        assert_eq!(done.load(Ordering::SeqCst), n, "every queued call ran");
        for c in calls {
            assert_eq!(c.await.unwrap().unwrap(), "ok");
        }
        let e = st.call(|s| s.integrity_check()).await.unwrap_err();
        assert!(matches!(e, CoreError::TaskFailed), "{e:?}");
        let threads = lock(&workers(&st).unwrap().shared.queue).threads;
        assert_eq!(threads, 0, "every worker exited");
    }

    #[test]
    fn a_panicking_write_reaches_the_caller_and_the_writer_survives() {
        let (_d, st) = store();
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            st.with_tx(|tx| -> Result<()> {
                tx.execute(INSERT_VIEWER, [])?;
                panic!("boom")
            })
        }));
        assert!(r.is_err());
        assert_eq!(viewers(&st), 0, "the panicking transaction rolled back");
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn a_write_waits_for_another_process_lock_instead_of_failing() {
        /// Whether the writer has met the other connection's lock: SQLite
        /// calls the busy handler only while the lock is held.
        static WAITED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
        fn waiting(_tries: i32) -> bool {
            *lock(&WAITED.0) = true;
            WAITED.1.notify_all();
            thread::yield_now();
            true
        }
        let (_d, st) = store();
        st.exec
            .write(|c| Ok(c.busy_handler(Some(waiting))?))
            .unwrap();
        let other = Connection::open(st.home().db_path()).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        thread::scope(|s| {
            s.spawn(move || {
                let mut waited = lock(&WAITED.0);
                while !*waited {
                    waited = WAITED
                        .1
                        .wait(waited)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                drop(waited);
                other.execute_batch("COMMIT").unwrap();
            });
            // Reading before writing: the write lock is still waited for.
            st.with_tx(|tx| {
                tx.query_row("SELECT COUNT(*) FROM viewers", [], |r| r.get::<_, i64>(0))?;
                Ok(tx.execute(INSERT_VIEWER, [])?)
            })
            .unwrap();
        });
        assert_eq!(viewers(&st), 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_call_whose_caller_gave_up_is_skipped() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let n = readers(&st).max();
        // Occupy every worker.
        let gate = Arc::new(Barrier::new(n + 1));
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let busy: Vec<_> = (0..n)
            .map(|_| {
                let (gate, started, st) = (gate.clone(), started.clone(), st.clone());
                tokio::spawn(async move {
                    st.call(move |_| {
                        started.fetch_add(1, Ordering::SeqCst);
                        gate.wait();
                        Ok(())
                    })
                    .await
                })
            })
            .collect();
        crate::test_util::until("every worker busy", || started.load(Ordering::SeqCst) == n).await;
        let ran = Arc::new(AtomicBool::new(false));
        let r = ran.clone();
        // Polled once, the call is queued behind the busy workers; its
        // caller then gives up on it.
        let mut call = Box::pin(st.call(move |_| {
            r.store(true, Ordering::SeqCst);
            Ok(())
        }));
        assert!(
            futures_util::FutureExt::now_or_never(&mut call).is_none(),
            "the call waits while queued"
        );
        drop(call);
        gate.wait();
        for b in busy {
            b.await.unwrap().unwrap();
        }
        // A later call runs, after the skipped one would have.
        let after = st.call(|s| s.integrity_check()).await.unwrap();
        assert_eq!(after, "ok");
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_panicking_call_fails_cleanly() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let e = st
            .call(|_| -> Result<()> { panic!("boom") })
            .await
            .unwrap_err();
        assert!(matches!(e, CoreError::TaskFailed));
        assert_eq!(st.call(|s| s.integrity_check()).await.unwrap(), "ok");
    }

    /// The lanes `q` hands out, as each job ends at once, until none is left
    /// or none may start.
    fn lanes(q: &mut Queue, bulk_cap: usize) -> Vec<Lane> {
        let mut out = Vec::new();
        while let Some((t, lane)) = q.next(bulk_cap) {
            t();
            if lane == Lane::Bulk {
                q.bulk_running -= 1;
            }
            out.push(lane);
        }
        out
    }

    fn queue(interactive: usize, bulk: usize) -> Queue {
        let mut q = Queue::default();
        for _ in 0..interactive {
            q.tasks.push_back(Box::new(|| {}));
        }
        for _ in 0..bulk {
            q.bulk.push_back(Box::new(|| {}));
        }
        q
    }

    #[test]
    fn interactive_jobs_go_first_and_bulk_ones_still_start() {
        use Lane::{Bulk as B, Interactive as I};
        let mut q = queue(10, 2);
        assert_eq!(lanes(&mut q, 1), [I, I, I, I, B, I, I, I, I, B, I, I]);
        // Bulk jobs alone start in turn.
        let mut q = queue(0, 3);
        assert_eq!(lanes(&mut q, 1), [B, B, B]);
    }

    #[test]
    fn bulk_jobs_never_exceed_their_cap() {
        let mut q = queue(0, 3);
        let (_a, first) = q.next(2).unwrap();
        let (_b, second) = q.next(2).unwrap();
        assert_eq!((first, second), (Lane::Bulk, Lane::Bulk));
        assert!(q.next(2).is_none(), "a third bulk job waits for one to end");
        // An interactive job still starts, and does not count as passing
        // the bulk job, which could not start.
        q.tasks.push_back(Box::new(|| {}));
        assert_eq!(q.next(2).map(|x| x.1), Some(Lane::Interactive));
        assert_eq!(q.passed, 0);
        q.bulk_running -= 1;
        assert_eq!(q.next(2).map(|x| x.1), Some(Lane::Bulk));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_interactive_call_runs_while_bulk_calls_fill_their_workers() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let base = readers(&st).max();
        let cap = base - 1;
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (started_tx, mut started) = tokio::sync::mpsc::unbounded_channel();
        // One more bulk call than may run: every worker but one is taken.
        let bulk: Vec<_> = (0..=cap)
            .map(|i| {
                let (st, gate, started_tx) = (st.clone(), gate.clone(), started_tx.clone());
                tokio::spawn(async move {
                    st.call_bulk(move |s| {
                        started_tx.send(i).unwrap();
                        let (open, opened) = &*gate;
                        let mut g = lock(open);
                        while !*g {
                            g = opened.wait(g).unwrap_or_else(PoisonError::into_inner);
                        }
                        drop(g);
                        s.integrity_check()
                    })
                    .await
                })
            })
            .collect();
        for _ in 0..cap {
            started.recv().await.unwrap();
        }
        let read = crate::test_util::within(
            "the interactive call beside the bulk ones",
            st.call(|s| s.integrity_check()),
        )
        .await;
        assert_eq!(read.unwrap(), "ok");
        assert!(
            started.try_recv().is_err(),
            "a bulk call took the last worker"
        );
        let (open, opened) = &*gate;
        *lock(open) = true;
        opened.notify_all();
        for b in bulk {
            assert_eq!(b.await.unwrap().unwrap(), "ok");
        }
        // A caller has its result just before its worker counts the bulk
        // job as ended; every count comes back down.
        crate::test_util::within("every bulk job counted as ended", async {
            while lock(&workers(&st).unwrap().shared.queue).bulk_running != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_returns_with_bulk_calls_queued_past_their_cap() {
        let (_d, st) = store();
        let st = Arc::new(st);
        let cap = readers(&st).max() - 1;
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (started_tx, mut started) = tokio::sync::mpsc::unbounded_channel();
        let bulk: Vec<_> = (0..cap + 2)
            .map(|i| {
                let (st, gate, started_tx) = (st.clone(), gate.clone(), started_tx.clone());
                tokio::spawn(async move {
                    st.call_bulk(move |s| {
                        started_tx.send(i).unwrap();
                        let (open, opened) = &*gate;
                        let mut g = lock(open);
                        while !*g {
                            g = opened.wait(g).unwrap_or_else(PoisonError::into_inner);
                        }
                        drop(g);
                        s.integrity_check()
                    })
                    .await
                })
            })
            .collect();
        // `cap` calls run and two wait in the queue behind them. (A call
        // holds its slot a moment before it is queued, so the slots taken
        // would not say they are queued.)
        for _ in 0..cap {
            started.recv().await.unwrap();
        }
        let queued = || workers(&st).map_or(0, |w| lock(&w.shared.queue).bulk.len());
        while queued() < 2 {
            tokio::task::yield_now().await;
        }
        // A thread of its own, not tokio's blocking pool: a shutdown that
        // hangs fails this test instead of hanging the runtime's exit.
        let (drained_tx, drained) = tokio::sync::oneshot::channel();
        let s = st.clone();
        thread::spawn(move || {
            s.shutdown();
            let _ = drained_tx.send(());
        });
        // The pool closes while bulk calls still wait past the cap.
        while !lock(&workers(&st).unwrap().shared.queue).closed {
            tokio::task::yield_now().await;
        }
        let (open, opened) = &*gate;
        *lock(open) = true;
        opened.notify_all();
        crate::test_util::within("the shutdown's return", drained)
            .await
            .unwrap();
        for b in bulk {
            assert_eq!(b.await.unwrap().unwrap(), "ok");
        }
        assert_eq!(lock(&workers(&st).unwrap().shared.queue).threads, 0);
    }

    // --- one connection ----------------------------------------------------

    fn query_only(st: &Store) -> bool {
        st.with_write(|c| Ok(c.query_row("PRAGMA query_only", [], |r| r.get(0))?))
            .unwrap()
    }

    #[test]
    fn one_connection_refuses_writes_in_a_read_and_takes_them_after() {
        let (_d, st) = single_store();
        let e = st
            .with_read(|c| Ok(c.execute(INSERT_VIEWER, [])?))
            .unwrap_err();
        assert!(
            matches!(&e, CoreError::Db(rusqlite::Error::SqliteFailure(f, _)) if f.code == rusqlite::ErrorCode::ReadOnly),
            "{e:?}"
        );
        assert!(!query_only(&st), "the read gave writes back");
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn one_connection_rolls_back_a_failed_or_panicking_job() {
        let (_d, st) = single_store();
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            st.with_read(|c| -> Result<()> {
                c.query_row("SELECT COUNT(*) FROM viewers", [], |r| r.get::<_, i64>(0))?;
                panic!("boom")
            })
        }));
        assert!(r.is_err());
        assert!(!query_only(&st));
        let e = st
            .with_tx(|tx| -> Result<()> {
                tx.execute(INSERT_VIEWER, [])?;
                Err(CoreError::TaskFailed)
            })
            .unwrap_err();
        assert!(matches!(e, CoreError::TaskFailed), "{e:?}");
        let r = std::panic::catch_unwind(AssertUnwindSafe(|| {
            st.with_tx(|tx| -> Result<()> {
                tx.execute(INSERT_VIEWER, [])?;
                panic!("boom")
            })
        }));
        assert!(r.is_err());
        assert_eq!(viewers(&st), 0, "both writes rolled back");
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
        assert_eq!(st.integrity_check().unwrap(), "ok");
    }

    /// `inner` run inside `outer` on one connection fails that call with
    /// `NestedJob`, rolls the outer job back, and leaves the connection
    /// serving the next job.
    fn refused_inside(
        outer: Job,
        inner: Job,
        run: impl FnOnce(&Store, &dyn Fn(&Store) -> Result<()>) -> Result<()>,
    ) {
        let (_d, st) = single_store();
        let nested = |st: &Store| match inner {
            Job::Read => st.with_read(|_| Ok(())),
            Job::Write => st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, []).map(|_| ())?)),
        };
        let e = run(&st, &nested).unwrap_err();
        assert!(
            matches!(e, CoreError::NestedJob { outer: o, inner: i } if o == outer.name() && i == inner.name()),
            "{e:?}"
        );
        assert_eq!(viewers(&st), 0, "nothing of either job was kept");
        assert!(!query_only(&st));
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn one_connection_refuses_a_write_inside_a_write() {
        refused_inside(Job::Write, Job::Write, |st, nested| {
            st.with_tx(|tx| {
                tx.execute(INSERT_VIEWER, [])?;
                nested(st)
            })
        });
    }

    #[test]
    fn one_connection_refuses_a_read_inside_a_write() {
        refused_inside(Job::Write, Job::Read, |st, nested| {
            st.with_tx(|_| nested(st))
        });
    }

    #[test]
    fn one_connection_refuses_a_write_inside_a_read() {
        refused_inside(Job::Read, Job::Write, |st, nested| {
            st.with_read(|_| nested(st))
        });
    }

    #[test]
    fn one_connection_refuses_a_read_inside_a_read() {
        refused_inside(Job::Read, Job::Read, |st, nested| {
            st.with_read(|_| nested(st))
        });
    }

    #[test]
    fn the_pool_runs_a_read_and_a_write_inside_a_read() {
        let (_d, st) = store();
        st.with_read(|_| {
            st.with_read(|_| Ok(()))?;
            st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, []).map(|_| ())?))
        })
        .unwrap();
        assert_eq!(viewers(&st), 1);
    }

    #[test]
    fn one_connection_has_no_read_limit() {
        let (_d, st) = single_store();
        st.set_read_limit(Duration::from_millis(1));
        let long = "WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM r WHERE x < 200000) SELECT COUNT(*) FROM r";
        let n = st
            .with_read(|c| Ok(c.query_row(long, [], |r| r.get::<_, i64>(0))?))
            .unwrap();
        assert_eq!(n, 200_000);
    }

    #[test]
    fn one_connection_lets_threads_take_turns() {
        let (_d, st) = single_store();
        let st = &st;
        thread::scope(|s| {
            for t in 0..4 {
                s.spawn(move || {
                    for i in 0..25 {
                        st.with_tx(|tx| {
                            Ok(tx.execute(
                                "INSERT INTO viewers (id, public_id, display_name, created_at)
                                 VALUES (?1, ?2, 'Ana', '2026-01-01T00:00:00.000Z')",
                                rusqlite::params![format!("v{t}-{i}"), format!("u_{t}{i:022}")],
                            )?)
                        })
                        .unwrap();
                        assert!(viewers(st) >= 1);
                    }
                });
            }
        });
        assert_eq!(viewers(st), 100);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn one_connection_runs_calls_inline_until_shutdown() {
        let (_d, st) = single_store();
        let st = Arc::new(st);
        let caller = thread::current().id();
        let ran_on = st.call(|_| Ok(thread::current().id())).await.unwrap();
        assert_eq!(ran_on, caller);
        assert_eq!(st.call_bulk(|s| s.integrity_check()).await.unwrap(), "ok");
        let e = st
            .call(|_| -> Result<()> { panic!("boom") })
            .await
            .unwrap_err();
        assert!(matches!(e, CoreError::TaskFailed), "{e:?}");
        st.shutdown();
        let e = st.call(|s| s.integrity_check()).await.unwrap_err();
        assert!(matches!(e, CoreError::TaskFailed), "{e:?}");
    }

    #[test]
    fn one_connection_opens_a_database_the_pool_made_and_the_pool_reopens_it() {
        let (d, st) = store();
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        let home = st.home().clone();
        drop(st);
        let conn = Connection::open(home.db_path()).unwrap();
        let content = Arc::new(clax_core::content::fs::FsContent::new(home.clone()));
        let one = Store::open_on(
            &home,
            conn,
            Arc::new(clax_core::working::SystemClock),
            content,
        )
        .unwrap();
        assert_eq!(viewers(&one), 1);
        let fk: bool = one
            .with_read(|c| Ok(c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?))
            .unwrap();
        assert!(fk);
        drop(one);
        let again = Store::open(&home).unwrap();
        assert_eq!(viewers(&again), 1);
        drop(d);
    }

    #[test]
    fn trim_memory_checkpoints_the_wal() {
        let (_d, st) = store();
        crate::test_util::artifact(&st, None);
        // A reader has been opened, so the trim reaches one besides the
        // write connection.
        assert_eq!(viewers(&st), 0);
        let r = st.trim_memory().unwrap();
        assert!(r.wal_frames > 0, "{r:?}");
        assert_eq!(r.checkpointed, r.wal_frames, "{r:?}");
        st.with_tx(|tx| Ok(tx.execute(INSERT_VIEWER, [])?)).unwrap();
        assert_eq!(viewers(&st), 1);
    }
}
