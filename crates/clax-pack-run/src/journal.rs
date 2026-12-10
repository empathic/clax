//! The journal of a library call's inner calls (the Pack API reference,
//! sections 8.6 and 8.9), and the places and seeds a run gives them.
//!
//! A library call runs again from the start after a crash, so each of its
//! inner calls has a row of its own under the outer call: the call's
//! operation, the SHA-256 of its arguments ([`args_hash`]) and its
//! outcome, a refusal included. A call made again at a place that holds
//! a row is answered from it; one that differs from it ends the library
//! call `replay_diverged`. [`InnerJournal`] is that journal as the host
//! sees it; [`MemoryJournal`] keeps it in memory (a pack's test, which
//! has no run). A run's journal keeps the rows in its call journal at
//! [`inner_seq`] places, which no script call or notice uses, and writes
//! a batch under the operation ID of its place, so the same batch made
//! again writes nothing.

use clax_bot_sandbox::{HostError, MaybeSendSync};
use clax_store::app_data::OpId;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use clax_store::bot_runs::args_hash;

/// The first place of the range the inner calls of library calls take in
/// a run's call journal, 2^52: above every place a script's call or an
/// `ending` notice takes (those stay under 2^32), and below 2^53, so
/// every place is exact as a JSON number in JavaScript.
pub const INNER_SEQ: i64 = 1 << 52;

/// The most inner calls one library call can make: an inner call's index
/// is one byte of its place ([`inner_seq`]), from 1. A library's call
/// limit is at most this ([`crate::LibraryLimits::validate`]).
pub const MAX_INNER_CALLS: u32 = 255;

/// How many levels of inner calls [`inner_seq`] places: a library the
/// script called, and below it, dependencies (section 8.10) three deep.
/// The validator refuses a pack whose chain is longer, by the same
/// constant.
pub use clax_pack::PLACE_LEVELS;

/// The outer places [`inner_seq`] encodes: a script's own calls, which
/// take places from 0 up, below 2^20.
pub const MAX_OUTER_SEQ: i64 = (1 << 20) - 1;

/// The place in a run's call journal of the inner call at `path` under
/// the script's call at place `outer_seq`:
/// `2^52 + outer_seq * 2^32 + Σ path[d] << (8 * (3 - d))`.
///
/// `path` is 1 to 4 one-based indices of at most 255 each: `[i]` is the
/// `i`-th inner call of the library the script called, and the levels
/// after the first are left for calls a library makes of another pack's
/// library (section 8.10), each one level deeper. Every place lies in
/// `[2^52, 2^53)`, and two paths under two outer places never meet.
///
/// The range is above every `ending` notice's place on purpose: a run's
/// readers of its script calls take places below the notices', so inner
/// rows are never read as the model script's calls, and a run that is
/// stopped gives them no call event (its outer call has one).
///
/// `None` for an `outer_seq` outside `0..=`[`MAX_OUTER_SEQ`], a path of
/// no index or more than four, and an index of 0.
#[must_use]
pub fn inner_seq(outer_seq: i64, path: &[u8]) -> Option<i64> {
    if !(0..=MAX_OUTER_SEQ).contains(&outer_seq)
        || path.is_empty()
        || path.len() > PLACE_LEVELS
        || path.contains(&0)
    {
        return None;
    }
    let below: i64 = path
        .iter()
        .enumerate()
        .map(|(d, &i)| i64::from(i) << (8 * (3 - d)))
        .sum();
    Some(INNER_SEQ + (outer_seq << 32) + below)
}

/// The place in a run's call journal of the trace of the library call the
/// script made at place `outer_seq`: `2^52 + outer_seq * 2^32`, below the
/// places of the call's inner calls ([`inner_seq`]), which no inner call
/// takes (an inner call's path has no index 0). The trace is what the run
/// keeps beside the inner calls' rows for the run's view: the call's
/// logs, its compute, and the short form of each inner call's arguments
/// ([`InnerJournal::saw`]).
///
/// `None` for an `outer_seq` outside `0..=`[`MAX_OUTER_SEQ`].
#[must_use]
pub fn trace_seq(outer_seq: i64) -> Option<i64> {
    (0..=MAX_OUTER_SEQ)
        .contains(&outer_seq)
        .then(|| INNER_SEQ + (outer_seq << 32))
}

/// A library call's seed for `Math.random` (section 8.9): the first four
/// bytes, read big-endian, of the SHA-256 of `op_id`, the UTF-8 text of
/// the outer call's operation ID (`bot:<run>:<step>:<seq>`). A pack's
/// test seeds with 0 instead.
#[must_use]
pub fn seed_of(op_id: &str) -> u32 {
    let hex = clax_core::audit::sha256_hex(op_id.as_bytes());
    u32::from_str_radix(&hex[..8], 16).unwrap_or(0)
}

/// One inner call's row: its operation, the SHA-256 of its arguments as
/// the script passed them ([`args_hash`]), and its outcome: `ok` and the
/// value, or not `ok` and `{code, message}`, with `op` (the failing
/// entry's index) and `path` for a batch that failed at one of its
/// entries.
#[derive(Clone, Debug, PartialEq)]
pub struct InnerRow {
    pub op: String,
    pub args_hash: String,
    pub ok: bool,
    pub result: Value,
}

impl InnerRow {
    /// The outcome the row holds, as the script's call settles with it.
    ///
    /// # Errors
    /// The refusal a row that is not `ok` holds.
    pub fn outcome(&self) -> Result<Value, HostError> {
        if self.ok {
            return Ok(self.result.clone());
        }
        let text = |k: &str| {
            self.result
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Err(HostError::new(text("code"), text("message")))
    }
}

/// The rows of one library call's inner calls, by index from 1: what the
/// library host reads before it answers a call, and keeps once it has.
/// A run's implementation keeps them in its call journal at
/// [`inner_seq`]`(outer_seq, &[i])`.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait InnerJournal: MaybeSendSync {
    /// The row an earlier attempt left at inner call `i` (1-based), if
    /// any.
    ///
    /// # Errors
    /// The journal could not be read; the library call ends `unavailable`.
    async fn row(&self, i: u8) -> Result<Option<InnerRow>, HostError>;

    /// Keeps call `i`'s row. A row already there is kept as it is.
    ///
    /// # Errors
    /// The journal could not be written; the library call ends
    /// `unavailable`.
    async fn keep(&self, i: u8, row: &InnerRow) -> Result<(), HostError>;

    /// Sees inner call `i`, of `op` on `args` as the library passed them,
    /// before a row answers it or it is performed: a run's journal keeps
    /// the short form of the arguments for the call's trace
    /// ([`trace_seq`]). It answers nothing and changes nothing the library
    /// observes; by default it does nothing.
    fn saw(&self, _i: u8, _op: &str, _args: &Value) {}

    /// The operation ID the batch at `i`, of the operation `op` with
    /// arguments of hash `args_hash`, is written under: the same for
    /// every attempt of the call, so the store answers a batch made again
    /// as it answered the first and writes nothing. `None` writes it with
    /// no operation ID.
    fn op_id(&self, i: u8, op: &str, args_hash: &str) -> Option<OpId>;
}

/// An [`InnerJournal`] in memory: a pack's test, which has no run, and
/// tests of replay. Each journal stands for one outer call: its batches
/// are written under `memory:<n>:<i>`, `n` this journal's own number in
/// the process, so two journals over one store never share an
/// operation ID.
///
/// A dependency's call one level below ([`MemoryJournal::nested`]) keeps
/// its rows in the same journal, under the path of the call that made
/// it, as a run keeps them at `inner_seq(outer, path)`.
#[derive(Clone, Debug)]
pub struct MemoryJournal {
    n: u64,
    prefix: Vec<u8>,
    rows: Arc<Mutex<BTreeMap<Vec<u8>, InnerRow>>>,
}

impl Default for MemoryJournal {
    fn default() -> MemoryJournal {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        MemoryJournal {
            n: NEXT.fetch_add(1, Ordering::Relaxed),
            prefix: Vec::new(),
            rows: Arc::default(),
        }
    }
}

impl MemoryJournal {
    #[must_use]
    pub fn new() -> MemoryJournal {
        MemoryJournal::default()
    }

    /// The rows kept at this journal's level, by index.
    #[must_use]
    pub fn rows(&self) -> BTreeMap<u8, InnerRow> {
        let d = self.prefix.len();
        self.lock()
            .iter()
            .filter(|(path, _)| path.len() == d + 1 && path.starts_with(&self.prefix))
            .map(|(path, row)| (path[d], row.clone()))
            .collect()
    }

    /// Every row kept, at every level, by its path from the top.
    #[must_use]
    pub fn all(&self) -> BTreeMap<Vec<u8>, InnerRow> {
        self.lock().clone()
    }

    /// Drops the row at `i`, as a crash between a write and its row
    /// leaves the journal.
    pub fn forget(&self, i: u8) {
        let path = self.path(i);
        self.lock().remove(&path);
    }

    /// The journal of the dependency call this journal's library makes at
    /// its inner call `i`: the same rows, one level below; `None` past
    /// the levels a run places ([`PLACE_LEVELS`]).
    #[must_use]
    pub fn nested(&self, i: u8) -> Option<MemoryJournal> {
        (self.prefix.len() + 1 < PLACE_LEVELS && i > 0).then(|| MemoryJournal {
            n: self.n,
            prefix: self.path(i),
            rows: self.rows.clone(),
        })
    }

    fn path(&self, i: u8) -> Vec<u8> {
        let mut path = self.prefix.clone();
        path.push(i);
        path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<Vec<u8>, InnerRow>> {
        self.rows.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl InnerJournal for MemoryJournal {
    async fn row(&self, i: u8) -> Result<Option<InnerRow>, HostError> {
        Ok(self.lock().get(&self.path(i)).cloned())
    }

    async fn keep(&self, i: u8, row: &InnerRow) -> Result<(), HostError> {
        let path = self.path(i);
        self.lock().entry(path).or_insert_with(|| row.clone());
        Ok(())
    }

    fn op_id(&self, i: u8, op: &str, args_hash: &str) -> Option<OpId> {
        let path: Vec<String> = self.path(i).iter().map(u8::to_string).collect();
        Some(OpId {
            id: format!("memory:{}:{}", self.n, path.join(".")),
            digest: format!("{op}:{args_hash}"),
        })
    }
}
