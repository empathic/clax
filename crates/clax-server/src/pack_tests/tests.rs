use super::*;
use clax_core::ArtifactId;
use clax_pack::{Differ, DocsDiff, Settings};
use clax_surface::Reserved;
use std::collections::BTreeMap;

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        BTreeMap::from([$(($path.to_string(), include_bytes!(concat!("../../../clax-pack/fixtures/board/", $path)).to_vec())),*])
    };
}

/// The reference's example pack, checked.
fn board() -> ValidPack {
    let files = fixture![
        "clax.json",
        "packs/board/pack.json",
        "packs/board/surface.d.ts",
        "packs/board/lib.js",
        "packs/board/skills/wip-limits.json",
        "packs/board/skills/wip-limits.md",
        "packs/board/agents/groomer.json",
        "packs/board/agents/groomer.txt",
        "packs/board/cases/move-archived.json",
        "packs/board/cases/move-to-doing.json",
    ];
    let report = clax_pack::check(&files, &Settings::default(), &Reserved::of(&[]));
    assert!(report.ok(), "{:#?}", report.refusals);
    report.valid.into_iter().next().unwrap()
}

/// A failed verdict of `name` whose call answered `got` and whose store
/// left `differ` documents of `body` each, with `logs`.
fn failed(got: Value, differ: usize, body: &Value, logs: &[&str]) -> (Verdict, Observed) {
    let object = body.as_object().unwrap().clone();
    let verdict = Verdict {
        status: Status::Failed,
        expected: Outcome::Result(json!({"id": "c1"})),
        got: Ok(got.clone()),
        documents: DocsDiff {
            missing: vec!["cards/gone".into()],
            unexpected: Vec::new(),
            differ: (0..differ)
                .map(|i| Differ {
                    path: format!("cards/c{i}"),
                    expected: object.clone(),
                    got: object.clone(),
                })
                .collect(),
        },
        why: Some("expected …".into()),
    };
    let observed = Observed {
        outcome: Ok(got),
        documents: Default::default(),
        logs: logs.iter().map(|l| (*l).to_string()).collect(),
        inconclusive: None,
    };
    (verdict, observed)
}

#[test]
fn a_report_lists_the_cases_that_did_not_pass_and_counts_the_rest() {
    let pack = board();
    let (v, o) = failed(
        json!({"id": "c1", "column": "Done"}),
        1,
        &json!({"a": 1}),
        &["moved"],
    );
    let passed = Verdict {
        status: Status::Passed,
        why: None,
        ..v.clone()
    };
    let results: CaseResults = vec![
        ("move-archived".into(), passed, o.clone()),
        ("move-to-doing".into(), v, o),
    ];
    let (status, report) = report_of(&pack, "b", &results);
    assert_eq!(status, TestStatus::Failed);
    assert_eq!(
        report,
        json!({
            "pack": "board", "hash": pack.hash.to_string(), "build": "b", "passed": 1, "total": 2,
            "cases": [{
                "name": "move-to-doing", "test": "board.move", "status": "failed",
                "expected": {"result": {"id": "c1"}},
                "got": {"result": {"id": "c1", "column": "Done"}},
                "documents": {"missing": ["cards/gone"], "unexpected": [],
                              "differ": [{"path": "cards/c0", "expected": {"a": 1}, "got": {"a": 1}}]},
                "logs": ["moved"],
            }],
        })
    );
    assert_eq!(
        sentence(&report),
        "packs/board: 1 of 2 tests failed (move-to-doing)"
    );
    // No case: passed, empty.
    let (status, report) = report_of(&pack, "b", &[]);
    assert_eq!(status, TestStatus::Passed);
    assert_eq!(
        (&report["total"], &report["cases"]),
        (&json!(0), &json!([]))
    );
}

#[test]
fn a_report_is_bounded_however_large_what_the_cases_hold() {
    let pack = board();
    let big = json!({"text": "x".repeat(3 * MESSAGE_BYTES)});
    let (v, o) = failed(
        big.clone(),
        40,
        &json!({"text": "y".repeat(2000)}),
        &["a log"; 50],
    );
    let results: CaseResults = (0..64)
        .map(|i| (format!("case-{i:02}"), v.clone(), o.clone()))
        .collect();
    let (status, report) = report_of(&pack, "b", &results);
    assert_eq!(status, TestStatus::Failed);
    assert!(size(&report) <= DETAIL_BYTES, "{}", size(&report));
    // A value over the bound is its JSON text cut, in a string.
    let first = &report["cases"][0];
    let got = first["got"]["result"].as_str().unwrap();
    assert!(got.ends_with('…') && got.len() <= MESSAGE_BYTES + '…'.len_utf8());
    // The first case's documents past the bound are counted.
    assert!(first["cut"].as_u64().unwrap() > 0, "{first}");
    // The cases past it are counted, and every one is named or counted.
    let listed = report["cases"].as_array().unwrap().len() as u64;
    assert_eq!(listed + report["more"].as_u64().unwrap(), 64);
    assert!(sentence(&report).ends_with(" more not listed"));
}

#[test]
fn a_refusal_of_undecided_tests_carries_the_route_that_accepts_each() {
    let pack = board();
    let why = "ran out of CPU (2000 ms) twice";
    let results: CaseResults = pack
        .cases
        .iter()
        .filter_map(|(name, case)| case.test().map(|t| (name, t)))
        .map(|(name, case)| {
            let o = Observed {
                outcome: Err(("unavailable".into(), why.into())),
                documents: case.documents.clone(),
                logs: Vec::new(),
                inconclusive: Some(why.into()),
            };
            (name.clone(), clax_pack::judge_case(case, &o), o)
        })
        .collect();
    let (status, report) = report_of(&pack, "b", &results);
    assert_eq!(status, TestStatus::Inconclusive);
    assert_eq!(report["cases"][0]["why"], why);
    let id = ArtifactId::generate();
    // A new clax: nothing to accept on, and the message says how to go on.
    let CoreError::PackRefused(r) = refusal(None, vec![(status, report.clone())]) else {
        panic!("a pack refusal");
    };
    assert!(r.detail["packs"][0].get("accept").is_none());
    assert!(r.message.ends_with(NEW_CLAX), "{}", r.message);
    let CoreError::PackRefused(r) = refusal(Some(&id), vec![(status, report)]) else {
        panic!("a pack refusal");
    };
    assert_eq!(r.code, CODE_TESTS_INCONCLUSIVE);
    assert_eq!(
        r.message,
        "packs/board: 2 of 2 tests could not be decided (move-archived, move-to-doing)"
    );
    assert_eq!(
        r.detail["packs"][0]["accept"],
        json!({"method": "PUT", "path": format!("/api/artifacts/{id}/pack-tests/{}", pack.hash)})
    );
    // A failed pack beside it makes the refusal tests_failed.
    let (v, o) = failed(json!(1), 0, &json!({}), &[]);
    let (fs, fr) = report_of(&pack, "b", &[("move-to-doing".into(), v, o)]);
    let CoreError::PackRefused(r) = refusal(
        Some(&id),
        vec![
            (fs, fr),
            (TestStatus::Inconclusive, r.detail["packs"][0].clone()),
        ],
    ) else {
        panic!("a pack refusal");
    };
    assert_eq!(r.code, CODE_TESTS_FAILED);
    assert_eq!(r.detail["packs"].as_array().unwrap().len(), 2);
}
