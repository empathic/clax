//! Failures of the documents, the journal and the gate around a library
//! call's write (sections 8.6, 8.8 and 8.9 of the Pack API reference):
//! before the batch reaches the store a call ends `unavailable`, which
//! may be made afresh; after, it ends interrupted, and the same call run
//! again over its journal writes nothing twice.

use crate::common::{lib, sandbox, tiny};
use async_trait::async_trait;
use clax_bot_sandbox::{CancelToken, HostError};
use clax_core::db::Rules;
use clax_core::{CoreError, Result};
use clax_pack::ValidPack;
use clax_pack_run::{
    AllowAll, Gate, InnerJournal, InnerRow, InnerWrite, LibraryCall, LibraryDocs, LibraryEnd,
    LibraryLimits, LibraryOutcome, MemoryJournal, ScratchDocs, call_library,
};
use clax_store::app_data::OpId;
use clax_store::docs::{BatchWrite, Doc, DocPage, Filter, Written};
use clax_store::landed::WriteFailed;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

/// Documents over a scratch store whose reads can be made to fail as an
/// unreachable store does, from the start or once a batch landed.
pub struct Faulty {
    pub inner: ScratchDocs,
    pub rules: Rules,
    pub fail_reads: AtomicBool,
    pub fail_reads_after_batch: AtomicBool,
    /// Cancelled once a batch landed: the run stopped after its write.
    pub cancel_after_batch: std::sync::Mutex<Option<CancelToken>>,
}

impl Faulty {
    pub fn new(seed: Value) -> Faulty {
        Faulty {
            inner: ScratchDocs::new(&serde_json::from_value(seed).unwrap()).unwrap(),
            rules: Rules::default(),
            fail_reads: AtomicBool::new(false),
            fail_reads_after_batch: AtomicBool::new(false),
            cancel_after_batch: std::sync::Mutex::new(None),
        }
    }

    fn read(&self) -> Result<()> {
        if self.fail_reads.load(Ordering::SeqCst) {
            Err(CoreError::LeaseLost)
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl LibraryDocs for Faulty {
    fn rules(&self) -> &Rules {
        &self.rules
    }
    async fn collections(&self) -> Result<Vec<String>> {
        self.read()?;
        self.inner.collections().await
    }
    async fn list(&self, c: &str, l: Option<usize>, cur: Option<String>) -> Result<DocPage> {
        self.read()?;
        self.inner.list(c, l, cur).await
    }
    async fn get(&self, c: &str, id: &str) -> Result<Option<Doc>> {
        self.read()?;
        self.inner.get(c, id).await
    }
    async fn query(&self, c: &str, f: Vec<Filter>, cur: Option<String>) -> Result<DocPage> {
        self.read()?;
        self.inner.query(c, f, cur).await
    }
    async fn batch(
        &self,
        call: &InnerWrite,
        writes: Vec<BatchWrite>,
        gate: &dyn Gate,
    ) -> std::result::Result<Vec<Written>, WriteFailed> {
        let out = self.inner.batch(call, writes, gate).await;
        if out.is_ok() && self.fail_reads_after_batch.load(Ordering::SeqCst) {
            self.fail_reads.store(true, Ordering::SeqCst);
        }
        if out.is_ok()
            && let Some(token) = self.cancel_after_batch.lock().unwrap().take()
        {
            token.cancel();
        }
        out
    }
}

/// A journal whose `keep` fails at one index, as an unreachable journal
/// does.
struct FailKeepAt(MemoryJournal, u8);

#[async_trait]
impl InnerJournal for FailKeepAt {
    async fn row(&self, i: u8) -> std::result::Result<Option<InnerRow>, HostError> {
        self.0.row(i).await
    }
    async fn keep(&self, i: u8, row: &InnerRow) -> std::result::Result<(), HostError> {
        if i == self.1 {
            return Err(HostError::new("io", "the journal is unreachable").retryable());
        }
        self.0.keep(i, row).await
    }
    fn op_id(&self, i: u8, op: &str, h: &str) -> Option<OpId> {
        self.0.op_id(i, op, h)
    }
}

/// A gate that refuses writes once withdrawn.
struct Withdrawable(AtomicBool);

#[async_trait]
impl Gate for Withdrawable {
    async fn check(&self, write: bool) -> std::result::Result<(), HostError> {
        if write && self.0.load(Ordering::SeqCst) {
            return Err(HostError::new("forbidden", "pack_data_changed: withdrawn"));
        }
        Ok(())
    }
}

/// `any` reads `cards/c1`, adds one to its `n` in its batch, reads it
/// again and answers the new `n`: an increment, which must never land
/// twice.
fn increment() -> ValidPack {
    tiny(&lib(
        "const c = await clax.db.get(\"cards\", \"c1\");\nawait clax.db.batch([{op: \"update\", collection: \"cards\", id: \"c1\", data: {n: c.data.n + 1}, if_version: c.version}]);\nconst after = await clax.db.get(\"cards\", \"c1\");\nreturn after.data.n;",
        "return 1;",
        "return null;",
    ))
}

fn seed() -> Value {
    json!({"cards": {"c1": {"n": 0}}})
}

async fn run(
    pack: &ValidPack,
    docs: &dyn LibraryDocs,
    journal: &dyn InnerJournal,
    gate: &dyn Gate,
) -> LibraryOutcome {
    let call = LibraryCall {
        pack,
        op: "any",
        args: vec![Value::Null],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    call_library(&sandbox(), &call, docs, journal, gate, &CancelToken::new()).await
}

async fn n(docs: &ScratchDocs) -> Value {
    docs.get("cards", "c1").await.unwrap().unwrap().data["n"].clone()
}

#[tokio::test]
async fn a_journal_that_fails_after_the_write_landed_interrupts_the_call() {
    let pack = increment();
    let docs = ScratchDocs::new(&serde_json::from_value(seed()).unwrap()).unwrap();
    let journal = FailKeepAt(MemoryJournal::new(), 2);
    let out = run(&pack, &docs, &journal, &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Interrupted);
    let e = out.settled.unwrap_err();
    assert_eq!(e.code, "unknown_outcome");
    assert!(!e.retryable);
    assert!(
        e.message.contains("It may have taken effect"),
        "{}",
        e.message
    );
    assert_eq!(n(&docs).await, json!(1));
    let seq = docs.doc_seq().unwrap();
    // The same call, over the same journal (now reachable), answers as
    // the write did and writes nothing more.
    let again = run(&pack, &docs, &journal.0, &AllowAll).await;
    assert_eq!(again.settled, Ok(json!(1)));
    assert_eq!(docs.doc_seq().unwrap(), seq);
    assert_eq!(n(&docs).await, json!(1));
}

#[tokio::test]
async fn a_store_that_fails_on_a_read_after_the_write_landed_interrupts_the_call() {
    let pack = increment();
    let docs = Faulty::new(seed());
    docs.fail_reads_after_batch.store(true, Ordering::SeqCst);
    let journal = MemoryJournal::new();
    let out = run(&pack, &docs, &journal, &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Interrupted);
    assert_eq!(out.settled.unwrap_err().code, "unknown_outcome");
    docs.fail_reads_after_batch.store(false, Ordering::SeqCst);
    docs.fail_reads.store(false, Ordering::SeqCst);
    let seq = docs.inner.doc_seq().unwrap();
    let again = run(&pack, &docs, &journal, &AllowAll).await;
    assert_eq!(again.settled, Ok(json!(1)));
    assert_eq!(docs.inner.doc_seq().unwrap(), seq, "one write");
    assert_eq!(n(&docs.inner).await, json!(1));
}

#[tokio::test]
async fn before_any_write_a_failure_is_unavailable_and_retryable() {
    let pack = increment();
    // The journal fails at the first read's row.
    let docs = ScratchDocs::new(&serde_json::from_value(seed()).unwrap()).unwrap();
    let out = run(
        &pack,
        &docs,
        &FailKeepAt(MemoryJournal::new(), 1),
        &AllowAll,
    )
    .await;
    assert_eq!(out.end, LibraryEnd::Unavailable);
    let e = out.settled.unwrap_err();
    assert_eq!(e.code, "unavailable");
    assert!(e.retryable);
    assert_eq!(n(&docs).await, json!(0));
    // The store fails at the first read.
    let docs = Faulty::new(seed());
    docs.fail_reads.store(true, Ordering::SeqCst);
    let out = run(&pack, &docs, &MemoryJournal::new(), &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Unavailable);
    assert!(out.settled.unwrap_err().retryable);
    assert_eq!(n(&docs.inner).await, json!(0));
}

#[tokio::test]
async fn a_landed_write_whose_row_was_lost_answers_as_it_did_though_the_gate_now_refuses() {
    let pack = increment();
    let docs = ScratchDocs::new(&serde_json::from_value(seed()).unwrap()).unwrap();
    let journal = MemoryJournal::new();
    let gate = Withdrawable(AtomicBool::new(false));
    let first = run(&pack, &docs, &journal, &gate).await;
    assert_eq!(first.settled, Ok(json!(1)));
    let seq = docs.doc_seq().unwrap();
    // A crash lost the batch's row, and the pack was withdrawn since.
    journal.forget(2);
    gate.0.store(true, Ordering::SeqCst);
    let again = run(&pack, &docs, &journal, &gate).await;
    assert_eq!(again.settled, Ok(json!(1)));
    assert_eq!(docs.doc_seq().unwrap(), seq, "one write");
    assert!(journal.rows()[&2].ok);
    // A call made afresh is refused by the gate, and writes nothing.
    let fresh = run(&pack, &docs, &MemoryJournal::new(), &gate).await;
    assert_eq!(fresh.settled.unwrap_err().code, "forbidden");
    assert_eq!(docs.doc_seq().unwrap(), seq);
}

/// A run cancelled after its library's batch landed, while the library
/// still runs: the call ends interrupted (`unknown_outcome`), never
/// `cancelled` as one that wrote nothing.
#[tokio::test]
async fn a_cancel_after_the_write_landed_interrupts_the_call() {
    let pack = tiny(&lib(
        "await clax.db.batch([{op: \"set\", collection: \"cards\", id: \"n\", data: {}}]);\nwhile (true) {}",
        "return 1;",
        "return null;",
    ));
    let docs = Faulty::new(seed());
    let cancel = CancelToken::new();
    *docs.cancel_after_batch.lock().unwrap() = Some(cancel.clone());
    let call = LibraryCall {
        pack: &pack,
        op: "any",
        args: vec![Value::Null],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    let journal = MemoryJournal::new();
    let out = call_library(&sandbox(), &call, &docs, &journal, &AllowAll, &cancel).await;
    assert_eq!(out.end, LibraryEnd::Interrupted, "{out:?}");
    assert_eq!(out.settled.unwrap_err().code, "unknown_outcome");
    // Cancelled before anything landed, it is a cancel.
    let docs = Faulty::new(seed());
    let cancel = CancelToken::new();
    cancel.cancel();
    let out = call_library(
        &sandbox(),
        &call,
        &docs,
        &MemoryJournal::new(),
        &AllowAll,
        &cancel,
    )
    .await;
    assert_eq!(out.end, LibraryEnd::Cancelled, "{out:?}");
}
