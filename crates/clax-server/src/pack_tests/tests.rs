use super::*;
use clax_pack::{Differ, DocsDiff, Outcome, Settings};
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
    // A check's detail names the case, and holds none of its values.
    assert_eq!(
        summary(&report),
        json!({"pack": "board", "hash": pack.hash.to_string(), "build": "b",
               "passed": 1, "total": 2, "failed": ["move-to-doing"], "inconclusive": []})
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
    // Its summary names at most `SUMMARY_NAMES` cases, and counts the rest.
    let s = summary(&report);
    let named = s["failed"].as_array().unwrap().len();
    assert!(named <= SUMMARY_NAMES);
    assert_eq!(named as u64 + s["more"].as_u64().unwrap(), 64);
    assert!(size(&s) < 4096, "{s}");
}

#[test]
fn undecided_tests_are_inconclusive_and_named_with_why() {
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
    assert_eq!(
        summary(&report)["inconclusive"],
        json!(["move-archived", "move-to-doing"])
    );
    assert_eq!(summary(&report)["failed"], json!([]));
}

#[test]
fn a_summary_names_at_most_its_limit_of_cases() {
    let cases: Vec<Value> = (0..40)
        .map(|i| json!({"name": format!("case-{i:02}"), "status": "failed", "got": {"result": 1}}))
        .collect();
    let report = json!({"pack": "board", "hash": "h", "build": "b", "passed": 0, "total": 40,
                        "cases": cases});
    let s = summary(&report);
    assert_eq!(s["failed"].as_array().unwrap().len(), SUMMARY_NAMES);
    assert_eq!(s["more"], json!(40 - SUMMARY_NAMES));
    assert!(s.get("cases").is_none() && s.get("got").is_none());
}
