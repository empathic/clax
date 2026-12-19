//! The move of a clax's documents into its object (the module docs' The
//! move), natively: the old object's side is `crate::app_data::LegacyDocs`
//! over pages in memory, as `AppDataDo` runs it over its storage, and an
//! object "restarts" as a new [`ObjectDocs`] over the same pages and mark.

use super::*;
use crate::app_data::LegacyDocs;
use crate::store::MemPages;
use clax_core::audit::AuditCtx;
use clax_core::db::{Caller, Level};
use clax_store::app_data::{Exported, WireCaller, WriteCtx};
use clax_store::docs::{DocQuery, Pin};
use serde_json::json;
use std::collections::VecDeque;

const AID: &str = "zafbtm2ff2jg";

fn aid() -> ArtifactId {
    ArtifactId::parse(AID).unwrap()
}

fn run<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

fn owner() -> WireCaller {
    WireCaller::from(&Caller::new(Level::Owner, None))
}

fn set(path: &str, data: serde_json::Value) -> AppDataOp {
    AppDataOp::Set {
        ctx: WriteCtx::of(&AuditCtx::DAEMON),
        caps: json!({"db": {}}),
        path: path.into(),
        data,
        pin: Pin::default(),
        caller: owner(),
    }
}

fn get(path: &str) -> AppDataOp {
    AppDataOp::Get {
        caps: json!({"db": {}}),
        path: path.into(),
        caller: owner(),
    }
}

fn query() -> AppDataOp {
    AppDataOp::Query {
        caps: json!({"db": {}}),
        query: DocQuery {
            collection: "t".into(),
            ..Default::default()
        },
        caller: owner(),
        view: None,
    }
}

fn import() -> AppDataOp {
    AppDataOp::Import {
        rows: Exported {
            artifact_id: AID.into(),
            docs: vec![],
            authors: vec![],
            leases: vec![],
            doc_seq: 0,
            fold_seq: 0,
        },
    }
}

/// One value in memory, failing each `put` of a value listed in `fail`
/// once.
#[derive(Clone, Default)]
struct MemMark {
    value: Rc<RefCell<Option<String>>>,
    fail: Rc<RefCell<Vec<String>>>,
}

impl Mark for MemMark {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.value.borrow().clone())
    }

    fn put(&self, value: &str) -> Result<(), String> {
        let mut fail = self.fail.borrow_mut();
        if let Some(i) = fail.iter().position(|v| v == value) {
            fail.remove(i);
            return Err(format!("the put of {value} failed"));
        }
        *self.value.borrow_mut() = Some(value.to_string());
        Ok(())
    }
}

fn pages_of(p: &Rc<MemPages>) -> MakePages {
    let p = p.clone();
    Box::new(move || Ok(p.clone() as Rc<dyn PageStore>))
}

/// A failure to inject into the old object, each once.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fail {
    /// The hand-over batch from this chunk.
    HandOver(u64),
    Release,
}

/// The old object: its store, its calls counted, failures and a pause in
/// its first hand-over injected.
struct Old {
    docs: LegacyDocs,
    pages: Rc<MemPages>,
    seal: MemMark,
    calls: Cell<usize>,
    fail: RefCell<Vec<Fail>>,
    /// Told when the first hand-over has sealed the object; it then waits
    /// for the receiver before it answers.
    pause: RefCell<
        Option<(
            tokio::sync::oneshot::Sender<()>,
            tokio::sync::oneshot::Receiver<()>,
        )>,
    >,
    batches: RefCell<VecDeque<u64>>,
}

impl Old {
    fn new() -> Rc<Old> {
        let pages = Rc::new(MemPages::default());
        let seal = MemMark::default();
        Rc::new(Old {
            docs: LegacyDocs::new(
                "app-old.db".into(),
                pages_of(&pages),
                Box::new(seal.clone()),
            ),
            pages,
            seal,
            calls: Cell::new(0),
            fail: RefCell::new(vec![]),
            pause: RefCell::new(None),
            batches: RefCell::new(VecDeque::new()),
        })
    }

    /// An old object holding `n` documents `t/<i>`, each of about 1 KiB,
    /// written one at a time (versions 1 to `n`).
    fn holding(n: usize) -> Rc<Old> {
        let old = Old::new();
        old.docs.apply(import()).checked().unwrap();
        for i in 0..n {
            old.docs
                .apply(set(
                    &format!("t/{i:03}"),
                    json!({"i": i, "pad": "x".repeat(1000)}),
                ))
                .checked()
                .unwrap();
        }
        old
    }

    fn failing(&self, f: Fail) -> bool {
        let mut fail = self.fail.borrow_mut();
        match fail.iter().position(|x| *x == f) {
            Some(i) => {
                fail.remove(i);
                true
            }
            None => false,
        }
    }

    fn has_store(&self) -> bool {
        self.pages.size("app-old.db").unwrap().is_some()
    }
}

/// The old object as one batch of chunks a hand-over: so a small store
/// takes several.
const BATCH: usize = CHUNK_SIZE;

#[derive(Clone)]
struct Shared(Rc<Old>);

#[async_trait::async_trait(?Send)]
impl OldDocs for Shared {
    async fn hand_over(&self, _aid: &ArtifactId, from: u64) -> Result<HandOver, String> {
        let old = &self.0;
        old.calls.set(old.calls.get() + 1);
        old.batches.borrow_mut().push_back(from);
        if old.failing(Fail::HandOver(from)) {
            return Err(format!("the hand-over from {from} failed"));
        }
        let out = old.docs.hand_over(from, BATCH)?;
        let pause = old.pause.borrow_mut().take();
        if let Some((sealed, go)) = pause {
            let _ = sealed.send(());
            let _ = go.await;
        }
        Ok(out)
    }

    async fn release(&self, _aid: &ArtifactId) -> Result<(), String> {
        let old = &self.0;
        old.calls.set(old.calls.get() + 1);
        if old.failing(Fail::Release) {
            return Err("the release failed".into());
        }
        old.docs.release()
    }

    async fn erase(&self, _aid: &ArtifactId) -> Result<(), String> {
        let old = &self.0;
        old.calls.set(old.calls.get() + 1);
        old.docs.forget_memory();
        old.pages.delete("app-old.db")?;
        *old.seal.value.borrow_mut() = None;
        Ok(())
    }
}

/// A clax's object's storage: what survives its restarts.
struct Object {
    pages: Rc<MemPages>,
    mark: MemMark,
    old: Rc<Old>,
}

impl Object {
    fn over(old: &Rc<Old>) -> Object {
        Object {
            pages: Rc::new(MemPages::default()),
            mark: MemMark::default(),
            old: old.clone(),
        }
    }

    /// The object as made at a (re)start.
    fn start(&self) -> ObjectDocs {
        ObjectDocs::new(
            "docs-new.db".into(),
            pages_of(&self.pages),
            Box::new(self.mark.clone()),
            Box::new(Shared(self.old.clone())),
        )
    }
}

fn docs_of(reply: AppDataReply) -> Vec<(String, u64, serde_json::Value)> {
    reply
        .into_page()
        .unwrap()
        .docs
        .into_iter()
        .map(|d| (d.path, d.version, d.data))
        .collect()
}

#[test]
fn documents_move_byte_for_byte_and_the_old_object_is_never_called_after() {
    let old = Old::holding(20);
    let before = docs_of(old.docs.apply(query()));
    let audit_before = old.docs.apply(AppDataOp::AuditSince { seq: 0 });
    let obj = Object::over(&old);
    let docs = obj.start();
    run(async {
        assert_eq!(docs_of(docs.call(&aid(), query()).await), before);
        assert_eq!(docs.state().unwrap(), Move::Moved);
        assert_eq!(
            docs.call(&aid(), AppDataOp::AuditSince { seq: 0 }).await,
            audit_before,
            "the audit records moved with them"
        );
        let batches = old.batches.borrow().len();
        assert!(batches > 2, "the file came in {batches} batches");
        assert!(old.docs.is_sealed().unwrap());
        assert!(!old.has_store(), "the old object let go of its file");
        let calls = old.calls.get();
        // The next write takes the next version; nothing reaches the old
        // object any more, across a restart too.
        let w = docs
            .call(&aid(), set("t/new", json!({})))
            .await
            .checked()
            .unwrap()
            .into_written()
            .unwrap();
        assert_eq!(w.doc.unwrap().version, 21);
        drop(docs);
        let again = obj.start();
        assert_eq!(docs_of(again.call(&aid(), query()).await).len(), 21);
        assert_eq!(old.calls.get(), calls);
    });
}

/// What makes one step of a move fail once.
type Breaks = Box<dyn Fn(&Old, &MemMark)>;

/// A crash at each step of the move (a failure, then a restart): the next
/// call finishes it, nothing lost and nothing twice.
#[test]
fn a_move_cut_short_at_any_step_is_finished_by_the_next_call() {
    let cases: Vec<(&str, Breaks)> = vec![
        (
            "the first hand-over",
            Box::new(|o, _| o.fail.borrow_mut().push(Fail::HandOver(0))),
        ),
        (
            "a later hand-over",
            Box::new(|o, _| o.fail.borrow_mut().push(Fail::HandOver(2))),
        ),
        (
            "marking it imported",
            Box::new(|_, m| m.fail.borrow_mut().push(IMPORTED.into())),
        ),
        (
            "the release",
            Box::new(|o, _| o.fail.borrow_mut().push(Fail::Release)),
        ),
        (
            "marking it moved",
            Box::new(|_, m| m.fail.borrow_mut().push(MOVED.into())),
        ),
    ];
    for (step, inject) in cases {
        let old = Old::holding(12);
        let before = docs_of(old.docs.apply(query()));
        let obj = Object::over(&old);
        inject(&old, &obj.mark);
        run(async {
            let first = obj.start();
            let _ = first.call(&aid(), query()).await;
            drop(first);
            // A write written meanwhile by a restarted object lands once,
            // after the documents moved.
            let next = obj.start();
            let w = next
                .call(&aid(), set("t/after", json!({})))
                .await
                .checked()
                .unwrap_or_else(|e| panic!("{step}: {e}"))
                .into_written()
                .unwrap();
            assert_eq!(w.doc.unwrap().version, 13, "{step}");
            let mut want = before.clone();
            want.push(("t/after".into(), 13, json!({})));
            assert_eq!(docs_of(next.call(&aid(), query()).await), want, "{step}");
            assert_eq!(next.state().unwrap(), Move::Moved, "{step}");
            assert!(
                !old.has_store(),
                "{step}: the old object let go of its file"
            );
        });
    }
}

/// A write that comes while the move runs waits for it and lands after
/// every document the old object held; one sent to the old object once it
/// was sealed is refused.
#[test]
fn a_write_racing_the_move_lands_after_it_and_one_at_the_old_object_is_refused() {
    let old = Old::holding(8);
    let obj = Object::over(&old);
    let docs = obj.start();
    let (sealed_tx, sealed) = tokio::sync::oneshot::channel();
    let (go, go_rx) = tokio::sync::oneshot::channel();
    *old.pause.borrow_mut() = Some((sealed_tx, go_rx));
    let (calling_tx, calling) = tokio::sync::oneshot::channel::<()>();
    let id = aid();
    run(async {
        let reader = docs.call(&id, query());
        let writer = async {
            sealed.await.unwrap();
            // At the old object, once sealed: refused, never lost silently.
            let refused = old.docs.apply(set("t/late", json!({}))).checked();
            assert!(
                matches!(&refused, Err(CoreError::Io(e)) if e.to_string().contains(crate::app_data::HANDED_OVER)),
                "{refused:?}"
            );
            let _ = calling_tx.send(());
            docs.call(&id, set("t/racing", json!({"r": 1}))).await
        };
        let release = async {
            calling.await.unwrap();
            let _ = go.send(());
        };
        let (read, wrote, ()) = futures_util::join!(reader, writer, release);
        assert_eq!(docs_of(read).len(), 8, "the read saw the moved documents");
        let w = wrote.checked().unwrap().into_written().unwrap();
        assert_eq!(
            w.doc.unwrap().version,
            9,
            "the racing write landed after the move"
        );
        let all = docs_of(docs.call(&aid(), query()).await);
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|(p, _, _)| p != "t/late"));
        let got = docs.call(&aid(), get("t/racing")).await.into_doc().unwrap();
        assert_eq!(got.unwrap().0.data, json!({"r": 1}));
    });
}

/// A clax whose old object holds no store moves at once (the old object
/// sealed all the same, so a write sent there later is refused); only an
/// import makes its store, as before.
#[test]
fn a_clax_with_no_old_store_moves_at_once_and_only_an_import_makes_one() {
    let old = Old::new();
    let obj = Object::over(&old);
    let docs = obj.start();
    run(async {
        assert!(matches!(
            docs.call(&aid(), AppDataOp::FoldMark).await.checked(),
            Err(CoreError::NotFound)
        ));
        assert_eq!(docs.state().unwrap(), Move::Moved);
        assert!(old.docs.is_sealed().unwrap());
        assert!(old.docs.apply(import()).checked().is_err(), "sealed");
        docs.call(&aid(), import()).await.checked().unwrap();
        docs.call(&aid(), set("t/a", json!({})))
            .await
            .checked()
            .unwrap();
        assert_eq!(docs_of(docs.call(&aid(), query()).await).len(), 1);
        assert_eq!(old.calls.get(), 1, "one hand-over, nothing to release");
    });
}

/// A deleted clax's erase erases its old object while its documents have
/// not moved, and never calls it once they have.
#[test]
fn an_erase_reaches_the_old_object_only_before_the_move() {
    let old = Old::holding(2);
    let obj = Object::over(&old);
    run(async {
        obj.start().before_erase(&aid()).await.unwrap();
        assert!(!old.has_store());
        assert_eq!(old.calls.get(), 1);
    });
    let old = Old::holding(2);
    let obj = Object::over(&old);
    run(async {
        let docs = obj.start();
        docs.call(&aid(), query()).await.checked().unwrap();
        let calls = old.calls.get();
        docs.before_erase(&aid()).await.unwrap();
        assert_eq!(old.calls.get(), calls);
    });
}

/// What the test route that forgets an object's copy keeps: its documents
/// and their mark, written back after its storage was deleted.
#[test]
fn kept_documents_are_restored_whole() {
    let old = Old::holding(5);
    let obj = Object::over(&old);
    let docs = obj.start();
    run(async {
        let before = docs_of(docs.call(&aid(), query()).await);
        let kept = docs.kept().unwrap();
        obj.pages.delete("docs-new.db").unwrap();
        *obj.mark.value.borrow_mut() = None;
        docs.restore(kept).unwrap();
        let calls = old.calls.get();
        assert_eq!(docs_of(docs.call(&aid(), query()).await), before);
        assert_eq!(old.calls.get(), calls, "still moved");
    });
}

/// The probe reads where the documents are without moving them.
#[test]
fn the_probe_moves_nothing() {
    let old = Old::holding(1);
    let obj = Object::over(&old);
    let docs = obj.start();
    let p = docs.probe("t/000").unwrap();
    assert_eq!(
        (p["moved"].as_str(), p["store"].as_bool()),
        (Some("owed"), Some(false))
    );
    assert_eq!(old.calls.get(), 0);
    run(async {
        docs.call(&aid(), query()).await.checked().unwrap();
    });
    let p = docs.probe("t/000").unwrap();
    assert_eq!(
        (p["moved"].as_str(), p["store"].as_bool()),
        (Some("moved"), Some(true))
    );
    assert_eq!(p["doc"]["data"]["i"], json!(0));
}

#[test]
fn a_hand_over_crosses_the_wire_whole() {
    let h = HandOver {
        size: Some(2 * CHUNK_SIZE as u64),
        chunks: vec![(0, vec![7; CHUNK_SIZE]), (1, vec![9; CHUNK_SIZE])],
        next: Some(2),
    };
    let wire = serde_json::to_string(&WireHandOver::from(&h)).unwrap();
    let back = HandOver::try_from(serde_json::from_str::<WireHandOver>(&wire).unwrap()).unwrap();
    assert_eq!(back, h);
    let short = r#"{"size": 1, "chunks": [[0, "AAAA"]], "next": null}"#;
    assert!(HandOver::try_from(serde_json::from_str::<WireHandOver>(short).unwrap()).is_err());
}
