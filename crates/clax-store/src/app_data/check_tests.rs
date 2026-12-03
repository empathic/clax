//! A store's [`DocCheck`]: what each write path offers it, that a refusal
//! writes nothing, and that a write of a collection it does not cover
//! costs nothing new and answers and stores byte for byte what a store
//! with no check does.

use super::*;
use crate::docs::{BatchOp, BatchWrite, StrReplace};
use clax_core::db::Level;
use clax_core::working::ManualClock;
use serde_json::json;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A check of the collection `agents` that keeps what it was offered and
/// refuses a body holding `"bad"`, counting what the store asks it.
#[derive(Default)]
struct Fake {
    covers: AtomicUsize,
    offered: Mutex<Vec<(String, String, Option<Value>)>>,
}

impl DocCheck for Fake {
    fn covers(&self, collection: &str) -> bool {
        self.covers.fetch_add(1, Ordering::Relaxed);
        collection == "agents"
    }

    fn check(
        &self,
        collection: &str,
        id: &str,
        body: Option<&Value>,
    ) -> std::result::Result<(), String> {
        self.offered
            .lock()
            .unwrap()
            .push((collection.into(), id.into(), body.cloned()));
        match body {
            Some(b) if b.get("bad").is_some() => Err(format!("unknown_field: /bad: {id}")),
            _ => Ok(()),
        }
    }
}

impl Fake {
    fn offered(&self) -> Vec<(String, String, Option<Value>)> {
        std::mem::take(&mut *self.offered.lock().unwrap())
    }
}

fn data(check: Option<Arc<Fake>>) -> AppData {
    let clock = Arc::new(ManualClock::at("2026-12-01T00:00:00Z"));
    let ad = AppData::open_in_memory(clock).unwrap();
    match check {
        Some(c) => ad.with_check(c),
        None => ad,
    }
}

fn ctx() -> WriteCtx {
    WriteCtx::of(&clax_core::audit::AuditCtx::DAEMON)
}

fn owner() -> Caller {
    Caller::new(Level::Owner, None)
}

fn lww() -> Pin {
    Pin {
        if_version: None,
        lww: true,
    }
}

fn refused_with(e: &CoreError, message: &str) {
    match e {
        CoreError::Invalid {
            code: "invalid_argument",
            message: m,
        } => assert_eq!(m, message),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_write_path_offers_the_body_it_would_leave() {
    let check = Arc::new(Fake::default());
    let ad = data(Some(check.clone()));
    let (w, rules, who) = (ctx(), Rules::default(), owner());
    let path = "agents/a";
    ad.doc_set(&w, &rules, path, json!({"t": "one", "n": 1}), lww(), &who)
        .unwrap();
    assert_eq!(
        check.offered(),
        vec![(
            "agents".into(),
            "a".into(),
            Some(json!({"t": "one", "n": 1}))
        )]
    );
    ad.doc_update(&w, &rules, path, json!({"n": 2}), lww(), &who)
        .unwrap();
    assert_eq!(
        check.offered()[0].2,
        Some(json!({"t": "one", "n": 2})),
        "an update offers its merged body"
    );
    let r = StrReplace {
        field: "t".into(),
        old_str: "one".into(),
        new_str: "two".into(),
        replace_all: false,
    };
    ad.doc_str_replace(&w, &rules, path, r, lww(), &who)
        .unwrap();
    assert_eq!(
        check.offered()[0].2,
        Some(json!({"t": "two", "n": 2})),
        "a str_replace offers its replaced text"
    );
    let a = Acquire {
        holder: "h".into(),
        ttl_ms: None,
        data: Some(json!({"held": true})),
    };
    ad.doc_acquire(&w, &rules, path, a, &who).unwrap();
    assert_eq!(
        check.offered()[0].2,
        Some(json!({"t": "two", "n": 2, "held": true})),
        "an acquire offers its merge"
    );
    let writes = vec![
        BatchWrite {
            path: "agents/b".into(),
            op: BatchOp::Set(json!({"k": 1})),
            if_version: None,
        },
        BatchWrite {
            path: "cards/c".into(),
            op: BatchOp::Set(json!({"k": 2})),
            if_version: None,
        },
    ];
    ad.doc_batch(&w, &rules, writes, true, &who).unwrap();
    assert_eq!(
        check.offered(),
        vec![("agents".into(), "b".into(), Some(json!({"k": 1})))],
        "a batch offers each entry it covers, and no other"
    );
    ad.doc_delete(&w, &rules, path, lww(), &who).unwrap();
    assert_eq!(
        check.offered(),
        vec![("agents".into(), "a".into(), None)],
        "a delete offers no body"
    );
}

#[test]
fn a_refused_write_writes_nothing_and_a_batch_is_refused_whole() {
    let check = Arc::new(Fake::default());
    let ad = data(Some(check.clone()));
    let (w, rules, who) = (ctx(), Rules::default(), owner());
    ad.doc_set(&w, &rules, "agents/a", json!({"t": "x"}), lww(), &who)
        .unwrap();
    let (seq, audit) = (ad.doc_seq().unwrap(), ad.audit_seq().unwrap());
    let still = |ad: &AppData| {
        assert_eq!(ad.doc_seq().unwrap(), seq, "no version taken");
        assert_eq!(ad.audit_seq().unwrap(), audit, "nothing recorded");
        let d = ad.doc_get(&rules, "agents/a", &who).unwrap().unwrap();
        assert_eq!((d.data, d.version), (json!({"t": "x"}), 1));
        assert_eq!(ad.doc_get(&rules, "cards/c", &who).unwrap(), None);
    };
    let e = ad
        .doc_set(&w, &rules, "agents/a", json!({"bad": 1}), lww(), &who)
        .unwrap_err();
    refused_with(&e, "unknown_field: /bad: a");
    still(&ad);
    let e = ad
        .doc_update(&w, &rules, "agents/a", json!({"bad": 1}), lww(), &who)
        .unwrap_err();
    refused_with(&e, "unknown_field: /bad: a");
    still(&ad);
    let a = Acquire {
        holder: "h".into(),
        ttl_ms: None,
        data: Some(json!({"bad": 1})),
    };
    let e = ad.doc_acquire(&w, &rules, "agents/a", a, &who).unwrap_err();
    refused_with(&e, "unknown_field: /bad: a");
    still(&ad);
    let writes = vec![
        BatchWrite {
            path: "cards/c".into(),
            op: BatchOp::Set(json!({"k": 1})),
            if_version: None,
        },
        BatchWrite {
            path: "agents/a".into(),
            op: BatchOp::Update(json!({"bad": 1})),
            if_version: None,
        },
    ];
    match ad.doc_batch(&w, &rules, writes, true, &who).unwrap_err() {
        CoreError::InBatch { op, path, error } => {
            assert_eq!((op, path.as_str()), (1, "agents/a"));
            refused_with(&error, "unknown_field: /bad: a");
        }
        other => panic!("{other:?}"),
    }
    still(&ad);
}

/// Every write path, on a collection the check does not cover: the
/// answers, as their JSON.
fn writes_elsewhere(ad: &AppData) -> Vec<String> {
    let (w, rules, who) = (ctx(), Rules::default(), owner());
    let show = |v: &dyn std::fmt::Debug| format!("{v:?}");
    let mut out = Vec::new();
    out.push(show(
        &ad.doc_set(&w, &rules, "cards/c", json!({"t": "one"}), lww(), &who)
            .unwrap(),
    ));
    out.push(show(
        &ad.doc_update(&w, &rules, "cards/c", json!({"n": 1}), lww(), &who)
            .unwrap(),
    ));
    let r = StrReplace {
        field: "t".into(),
        old_str: "one".into(),
        new_str: "two".into(),
        replace_all: false,
    };
    out.push(show(
        &ad.doc_str_replace(&w, &rules, "cards/c", r, lww(), &who)
            .unwrap(),
    ));
    let a = Acquire {
        holder: "h".into(),
        ttl_ms: None,
        data: Some(json!({"held": true})),
    };
    out.push(show(
        &ad.doc_acquire(&w, &rules, "cards/c", a, &who).unwrap(),
    ));
    let writes = vec![
        BatchWrite {
            path: "cards/d".into(),
            op: BatchOp::Set(json!({"k": 1})),
            if_version: None,
        },
        BatchWrite {
            path: "notes/n".into(),
            op: BatchOp::Set(json!({"k": 2})),
            if_version: None,
        },
    ];
    out.push(show(&ad.doc_batch(&w, &rules, writes, true, &who).unwrap()));
    out.push(show(
        &ad.doc_delete(&w, &rules, "cards/c", lww(), &who).unwrap(),
    ));
    out
}

#[test]
fn a_write_the_check_does_not_cover_costs_one_comparison_and_changes_nothing() {
    let check = Arc::new(Fake::default());
    let checked = data(Some(check.clone()));
    let plain = data(None);
    let answers = writes_elsewhere(&checked);
    assert_eq!(answers, writes_elsewhere(&plain), "the same answers");
    // Seven documents written (a batch's two), each asked about once, and
    // none offered: no body was walked.
    assert_eq!(check.covers.load(Ordering::Relaxed), 7);
    assert_eq!(check.offered(), Vec::new());
    let everything = |ad: &AppData| {
        let docs = ad
            .copy_out(&Rules::default(), &owner(), usize::MAX, usize::MAX)
            .unwrap();
        let audit: Vec<String> = ad
            .audit_since(0)
            .unwrap()
            .iter()
            .map(|r| format!("{r:?}"))
            .collect();
        (format!("{docs:?}"), audit, ad.doc_seq().unwrap())
    };
    assert_eq!(
        everything(&checked),
        everything(&plain),
        "the same documents, versions and records"
    );
}
