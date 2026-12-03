//! A library's call of another pack's library (section 8.10 of the Pack
//! API reference) stopped at each boundary of the nested call: before its
//! dependency's write a stop is `unavailable`; from the moment that write
//! reached the store (in the dependency, or recorded only by the store)
//! the caller's call ends interrupted, never with a refusal, and the
//! same call made again over its journal answers as it did and writes
//! nothing twice.

use crate::common::sandbox;
use crate::interrupted::Faulty;
use async_trait::async_trait;
use clax_bot_sandbox::{CancelToken, HostError};
use clax_pack::ValidPack;
use clax_pack_run::{
    AllowAll, Deps, Gate, InnerJournal, InnerRow, Level, LibraryCall, LibraryDocs, LibraryEnd,
    LibraryLimits, LibraryOutcome, MemoryJournal, Nest, ScratchDocs, Tree, call_library_at,
};
use clax_store::app_data::OpId;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// The packs `t` and `d`: `d.inc` reads `cards/c1`, adds one to its `n`
/// in its batch and answers the new `n`; `t.any` calls it, then reads the
/// card itself and answers both.
fn packs() -> Vec<ValidPack> {
    let surface = |name: &str, op: &str, tag: &str| {
        format!(
            "/** Tests. */\ndeclare const {name}: {{\n  /** An operation. {tag} */\n  {op}(): Promise<unknown>;\n}};\n"
        )
    };
    let files: BTreeMap<String, Vec<u8>> = [
        ("clax.json", r#"{"capabilities": {"db": {}}, "bot": {"packs": ["t", "d"]}}"#.to_string()),
        ("packs/t/pack.json", r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}, "packs": {"d": ["inc"]}}}"#.to_string()),
        ("packs/t/surface.d.ts", surface("t", "any", "@write")),
        ("packs/t/lib.js", "export async function any() {\n  const v = await clax.d.inc();\n  const c = await clax.db.get(\"cards\", \"c1\");\n  return [v, c.data.n];\n}\n".to_string()),
        ("packs/d/pack.json", r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": ["cards"]}}}"#.to_string()),
        ("packs/d/surface.d.ts", surface("d", "inc", "@write")),
        ("packs/d/lib.js", "export async function inc() {\n  const c = await clax.db.get(\"cards\", \"c1\");\n  await clax.db.batch([{op: \"update\", collection: \"cards\", id: \"c1\", data: {n: c.data.n + 1}, if_version: c.version}]);\n  const after = await clax.db.get(\"cards\", \"c1\");\n  return after.data.n;\n}\n".to_string()),
    ]
    .into_iter()
    .map(|(p, t)| (p.to_string(), t.into_bytes()))
    .collect();
    let report = clax_pack::check(
        &files,
        &clax_pack::Settings::default(),
        &clax_surface::Reserved::of(&[]),
    );
    assert!(report.ok(), "{:#?}", report.refusals);
    report.valid
}

/// A journal whose `keep` fails at one path, as an unreachable journal
/// does, at every level of the tree.
struct FailKeep {
    journal: MemoryJournal,
    path: Vec<u8>,
    at: Vec<u8>,
}

#[async_trait]
impl InnerJournal for FailKeep {
    async fn row(&self, i: u8) -> Result<Option<InnerRow>, HostError> {
        self.journal.row(i).await
    }
    async fn keep(&self, i: u8, row: &InnerRow) -> Result<(), HostError> {
        let mut here = self.path.clone();
        here.push(i);
        if here == self.at {
            return Err(HostError::new("io", "the journal is unreachable").retryable());
        }
        self.journal.keep(i, row).await
    }
    fn op_id(&self, i: u8, op: &str, h: &str) -> Option<OpId> {
        self.journal.op_id(i, op, h)
    }
}

/// A gate a test withdraws: writes refused, at every level.
struct Withdrawable(AtomicBool);

#[async_trait]
impl Gate for Withdrawable {
    async fn check(&self, write: bool) -> Result<(), HostError> {
        if write && self.0.load(Ordering::SeqCst) {
            return Err(HostError::new("forbidden", "the approval was withdrawn"));
        }
        Ok(())
    }
}

/// A level over one journal (its keeps failing at `fail`), one store and
/// one gate.
struct TestLevel<'a> {
    journal: FailKeep,
    docs: &'a dyn LibraryDocs,
    gate: &'a dyn Gate,
}

#[async_trait]
impl Level for TestLevel<'_> {
    fn journal(&self) -> &dyn InnerJournal {
        &self.journal
    }
    fn docs(&self) -> &dyn LibraryDocs {
        self.docs
    }
    fn gate(&self) -> &dyn Gate {
        self.gate
    }
    async fn below(
        &self,
        i: u8,
        _pack: &ValidPack,
    ) -> Result<Option<Box<dyn Level + '_>>, HostError> {
        let mut path = self.journal.path.clone();
        path.push(i);
        Ok(self.journal.journal.nested(i).map(|journal| {
            Box::new(TestLevel {
                journal: FailKeep {
                    journal,
                    path,
                    at: self.journal.at.clone(),
                },
                docs: self.docs,
                gate: self.gate,
            }) as Box<dyn Level + '_>
        }))
    }
}

async fn run(
    packs: &[ValidPack],
    docs: &dyn LibraryDocs,
    journal: &MemoryJournal,
    fail: &[u8],
    gate: &dyn Gate,
) -> LibraryOutcome {
    let pack = packs.iter().find(|p| p.name == "t").unwrap();
    let call = LibraryCall {
        pack,
        op: "any",
        args: vec![],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    let level = TestLevel {
        journal: FailKeep {
            journal: journal.clone(),
            path: Vec::new(),
            at: fail.to_vec(),
        },
        docs,
        gate,
    };
    let sandbox = sandbox();
    let cancel = CancelToken::new();
    let tree = Tree::new(LibraryLimits::default());
    // As a run's session does: a call the journal holds rows of was begun
    // by an earlier attempt, and its write may have landed.
    if !journal.all().is_empty() {
        tree.began();
    }
    let deps = Deps {
        packs,
        sandbox: &sandbox,
        cancel: &cancel,
    };
    let nest = Nest::new(deps, &level, 0, 0, &tree);
    call_library_at(&call, nest).await
}

/// A gate that lets its first `allow` checks through and refuses every
/// later one, counting them.
struct Counting {
    allow: usize,
    asked: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl Gate for Counting {
    async fn check(&self, _write: bool) -> Result<(), HostError> {
        if self.asked.fetch_add(1, Ordering::SeqCst) >= self.allow {
            return Err(HostError::new("forbidden", "the approval was withdrawn"));
        }
        Ok(())
    }
}

fn store() -> ScratchDocs {
    ScratchDocs::new(&serde_json::from_value(json!({"cards": {"c1": {"n": 0}}})).unwrap()).unwrap()
}

async fn n(docs: &ScratchDocs) -> Value {
    docs.get("cards", "c1").await.unwrap().unwrap().data["n"].clone()
}

#[tokio::test]
async fn a_dependency_call_answers_and_its_rows_nest_under_it() {
    let packs = packs();
    let docs = store();
    let journal = MemoryJournal::new();
    let out = run(&packs, &docs, &journal, &[], &AllowAll).await;
    assert_eq!(out.settled, Ok(json!([1, 1])));
    assert!(out.landed);
    // Two sandboxes were alive at once: the tree's memory is both.
    let one = LibraryLimits::default().0.memory_bytes;
    assert_eq!(out.usage.memory_bytes, 2 * one);
    let rows: Vec<(Vec<u8>, String)> = journal.all().into_iter().map(|(p, r)| (p, r.op)).collect();
    assert_eq!(
        rows,
        [
            (vec![1], "d.inc".to_string()),
            (vec![1, 1], "db.get".to_string()),
            (vec![1, 2], "db.batch".to_string()),
            (vec![1, 3], "db.get".to_string()),
            (vec![2], "db.get".to_string()),
        ]
    );
    // Made again over its journal, nothing runs and nothing is written.
    let seq = docs.doc_seq().unwrap();
    let again = run(&packs, &docs, &journal, &[], &AllowAll).await;
    assert_eq!(again.settled, Ok(json!([1, 1])));
    assert_eq!(docs.doc_seq().unwrap(), seq);
}

/// A stop at each place of the tree after the dependency's batch reached
/// the store: the call ends interrupted; made again over the journal, it
/// answers as the write did and writes nothing more.
#[tokio::test]
async fn a_stop_after_the_dependency_s_write_interrupts_the_call_at_every_boundary() {
    for fail in [vec![1, 2], vec![1, 3], vec![1], vec![2]] {
        let packs = packs();
        let docs = store();
        let journal = MemoryJournal::new();
        let out = run(&packs, &docs, &journal, &fail, &AllowAll).await;
        assert_eq!(out.end, LibraryEnd::Interrupted, "{fail:?}");
        assert_eq!(out.settled.unwrap_err().code, "unknown_outcome", "{fail:?}");
        assert_eq!(n(&docs).await, json!(1), "{fail:?}");
        let seq = docs.doc_seq().unwrap();
        let again = run(&packs, &docs, &journal, &[], &AllowAll).await;
        assert_eq!(again.settled, Ok(json!([1, 1])), "{fail:?}");
        assert_eq!(docs.doc_seq().unwrap(), seq, "{fail:?}: one write");
    }
}

/// The dependency's batch and the dependency call's own row lost (a crash
/// right after the store wrote), and the approval withdrawn since: the
/// store's record of the batch's operation ID answers it, before any gate
/// could refuse it.
#[tokio::test]
async fn a_landed_dependency_write_whose_rows_were_lost_answers_as_it_did_though_the_gate_now_refuses()
 {
    let packs = packs();
    let docs = store();
    let journal = MemoryJournal::new();
    let gate = Withdrawable(AtomicBool::new(false));
    assert_eq!(
        run(&packs, &docs, &journal, &[], &gate).await.settled,
        Ok(json!([1, 1]))
    );
    let seq = docs.doc_seq().unwrap();
    journal.forget(1);
    journal.forget(2);
    journal.nested(1).unwrap().forget(2);
    journal.nested(1).unwrap().forget(3);
    gate.0.store(true, Ordering::SeqCst);
    let again = run(&packs, &docs, &journal, &[], &gate).await;
    assert_eq!(again.settled, Ok(json!([1, 1])));
    assert_eq!(docs.doc_seq().unwrap(), seq, "one write");
}

#[tokio::test]
async fn a_stop_before_the_dependency_s_write_is_unavailable() {
    let packs = packs();
    // The dependency's first read's row cannot be kept.
    let docs = store();
    let out = run(&packs, &docs, &MemoryJournal::new(), &[1, 1], &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Unavailable);
    let e = out.settled.unwrap_err();
    assert_eq!((e.code.as_str(), e.retryable), ("unavailable", true));
    assert_eq!(n(&docs).await, json!(0));
    // The store fails at the dependency's first read.
    let docs = Faulty::new(json!({"cards": {"c1": {"n": 0}}}));
    docs.fail_reads.store(true, Ordering::SeqCst);
    let out = run(&packs, &docs, &MemoryJournal::new(), &[], &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Unavailable);
    assert!(out.settled.unwrap_err().retryable);
}

/// The gate is asked by the caller before its dependency's write, by the
/// dependency's read and inside its batch; once that batch landed, no
/// level of the tree asks it again: a withdrawal after it refuses nothing
/// the tree does next (the caller's own read included).
#[tokio::test]
async fn once_a_write_of_the_tree_landed_no_level_asks_the_gate() {
    let packs = packs();
    let docs = store();
    let gate = Counting {
        allow: 3,
        asked: std::sync::atomic::AtomicUsize::new(0),
    };
    let out = run(&packs, &docs, &MemoryJournal::new(), &[], &gate).await;
    assert_eq!(out.settled, Ok(json!([1, 1])));
    assert_eq!(gate.asked.load(Ordering::SeqCst), 3);
    // Withdrawn before the caller's call of its dependency's write: that
    // call is refused before the dependency runs.
    let docs = store();
    let gate = Withdrawable(AtomicBool::new(true));
    let journal = MemoryJournal::new();
    let out = run(&packs, &docs, &journal, &[], &gate).await;
    let e = out.settled.unwrap_err();
    assert_eq!(e.code, "forbidden", "{e:?}");
    let rows: Vec<(Vec<u8>, String)> = journal.all().into_iter().map(|(p, r)| (p, r.op)).collect();
    assert_eq!(rows, [(vec![1], "d.inc".to_string())]);
    assert_eq!(n(&docs).await, json!(0));
}

/// A row of a dependency operation tagged `@read`, replayed, says nothing
/// was written: the tree has not landed, and a failure after it is
/// `unavailable`, retryable.
#[tokio::test]
async fn a_replayed_read_of_a_dependency_does_not_land_the_tree() {
    let surface = |name: &str, op: &str, tag: &str| {
        format!(
            "/** Tests. */\ndeclare const {name}: {{\n  /** An operation. {tag} */\n  {op}(): Promise<unknown>;\n}};\n"
        )
    };
    let files: BTreeMap<String, Vec<u8>> = [
        ("clax.json", r#"{"capabilities": {"db": {}}, "bot": {"packs": ["t", "d"]}}"#.to_string()),
        ("packs/t/pack.json", r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}, "packs": {"d": ["peek"]}}}"#.to_string()),
        ("packs/t/surface.d.ts", surface("t", "any", "@write")),
        ("packs/t/lib.js", "export async function any() {\n  const v = await clax.d.peek();\n  const c = await clax.db.get(\"cards\", \"c1\");\n  return [v, c.data.n];\n}\n".to_string()),
        ("packs/d/pack.json", r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards"], "write": []}}}"#.to_string()),
        ("packs/d/surface.d.ts", surface("d", "peek", "@read")),
        ("packs/d/lib.js", "export async function peek() {\n  return (await clax.db.get(\"cards\", \"c1\")).data.n;\n}\n".to_string()),
    ]
    .into_iter()
    .map(|(p, t)| (p.to_string(), t.into_bytes()))
    .collect();
    let report = clax_pack::check(
        &files,
        &clax_pack::Settings::default(),
        &clax_surface::Reserved::of(&[]),
    );
    assert!(report.ok(), "{:#?}", report.refusals);
    let packs = report.valid;
    // The first attempt keeps the dependency call's row, then its own
    // read's row cannot be kept.
    let docs = store();
    let journal = MemoryJournal::new();
    let out = run(&packs, &docs, &journal, &[2], &AllowAll).await;
    assert_eq!(out.end, LibraryEnd::Unavailable);
    assert!(!out.landed);
    // Made again, the read's row answers; the store then fails.
    let faulty = Faulty::new(json!({"cards": {"c1": {"n": 0}}}));
    faulty.fail_reads.store(true, Ordering::SeqCst);
    let journal_rows = MemoryJournal::new();
    let first = run(&packs, &docs, &journal_rows, &[], &AllowAll).await;
    assert_eq!(first.settled, Ok(json!([0, 0])));
    journal_rows.forget(2);
    let tree = Tree::new(LibraryLimits::default());
    let level = TestLevel {
        journal: FailKeep {
            journal: journal_rows.clone(),
            path: Vec::new(),
            at: Vec::new(),
        },
        docs: &faulty,
        gate: &AllowAll,
    };
    let sandbox = sandbox();
    let cancel = CancelToken::new();
    let pack = packs.iter().find(|p| p.name == "t").unwrap();
    let call = LibraryCall {
        pack,
        op: "any",
        args: vec![],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    let deps = Deps {
        packs: &packs,
        sandbox: &sandbox,
        cancel: &cancel,
    };
    let again = call_library_at(&call, Nest::new(deps, &level, 0, 0, &tree)).await;
    assert_eq!(again.end, LibraryEnd::Unavailable, "{again:?}");
    assert!(!again.landed);
    assert!(again.settled.unwrap_err().retryable);
}

/// A sandbox that keeps the title and `nests` of each script it is given,
/// in the order they start, and runs it in the native sandbox.
struct Nests {
    seen: std::sync::Mutex<Vec<(String, u8, bool)>>,
}

#[async_trait]
impl clax_bot_sandbox::Sandbox for Nests {
    async fn run(
        &self,
        script: &clax_bot_sandbox::Script,
        host: &dyn clax_bot_sandbox::Host,
        limits: &clax_bot_sandbox::Limits,
        cancel: &CancelToken,
    ) -> clax_bot_sandbox::ScriptOutcome {
        self.seen
            .lock()
            .unwrap()
            .push((script.title.clone(), script.nests, script.body_checked));
        clax_bot_sandbox::Sandbox::run(&sandbox(), script, host, limits, cancel).await
    }
}

/// A library reserves the depth its dependencies can reach below it, and
/// each one below what is left below it: `t` calls `d`, which calls
/// nothing, so `t`'s script may start one run below it and `d`'s none.
/// The outer call here is made as `run_case` makes a pack's case at a
/// publish (`call_library_at` at depth 0 over the version's packs), so a
/// case's outermost load reserves 1 + its dependency depth; each body is
/// one the validator checked.
#[tokio::test]
async fn each_library_s_script_nests_the_depth_of_the_chain_below_it() {
    let packs = packs();
    assert_eq!(clax_pack_run::chain_levels("t", &packs), 2);
    assert_eq!(clax_pack_run::chain_levels("d", &packs), 1);
    assert_eq!(clax_pack_run::chain_levels("nothing", &packs), 0);
    let docs = store();
    let level = clax_pack_run::MemoryLevel {
        journal: MemoryJournal::new(),
        docs: &docs,
    };
    let nests = Nests {
        seen: std::sync::Mutex::new(Vec::new()),
    };
    let cancel = CancelToken::new();
    let pack = packs.iter().find(|p| p.name == "t").unwrap();
    let call = LibraryCall {
        pack,
        op: "any",
        args: vec![],
        now_ms: 0,
        seed: 0,
        limits: LibraryLimits::default(),
    };
    let tree = Tree::new(LibraryLimits::default());
    let deps = Deps {
        packs: &packs,
        sandbox: &nests,
        cancel: &cancel,
    };
    let out = call_library_at(&call, Nest::new(deps, &level, 0, 0, &tree)).await;
    assert_eq!(out.settled, Ok(json!([1, 1])));
    assert_eq!(
        *nests.seen.lock().unwrap(),
        [
            ("t/lib.js".to_string(), 1, true),
            ("d/lib.js".to_string(), 0, true)
        ]
    );
    // Called with no dependency among the packs given, `t` reserves
    // nothing below it.
    nests.seen.lock().unwrap().clear();
    let alone = Deps {
        packs: &packs[..0],
        sandbox: &nests,
        cancel: &cancel,
    };
    let tree = Tree::new(LibraryLimits::default());
    let _ = call_library_at(&call, Nest::new(alone, &level, 0, 0, &tree)).await;
    assert_eq!(
        nests.seen.lock().unwrap()[0],
        ("t/lib.js".to_string(), 0, true)
    );
}
