//! A pack's cases run and judged (sections 7.4 and 9.2 of the Pack API
//! reference): the reference's board pack, and copies of it changed.

use crate::common::{Counting, Files, board, board_files, edited, lib, sandbox, tiny, valid};
use clax_bot_js::{CpuClock, CpuMeter};
use clax_bot_sandbox::Limits;
use clax_pack::{LibraryTest, Observed, Outcome, Status, Verdict};
use clax_pack_run::{LibraryLimits, run_case, run_cases};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn verdicts(results: &[(String, Verdict, Observed)]) -> Vec<(&str, Status)> {
    results
        .iter()
        .map(|(n, v, _)| (n.as_str(), v.status))
        .collect()
}

/// The seed of `move-to-doing.json`, with which a case of a copy of the
/// board starts.
const SEED: &str = r#"{
    "cards": {
      "c1": { "title": "Write the spec", "column": "Backlog" },
      "c2": { "title": "Review", "column": "Doing" }
    },
    "columns": {
      "Backlog": { "position": 0 },
      "Doing": { "position": 1, "wip_limit": 2 },
      "Done": { "position": 2 }
    }
  }"#;

/// `files` with the case `name` added: a call `board.move("c1", to)` on
/// `seed`, expecting `expect`.
fn with_case(mut files: Files, name: &str, seed: &str, to: &str, expect: &str) -> Files {
    files.insert(
        format!("packs/board/cases/{name}.json"),
        format!(
            "{{\"test\": \"board.move\", \"documents\": {seed}, \"args\": [\"c1\", \"{to}\"], \"expect\": {expect}}}\n"
        )
        .into_bytes(),
    );
    files
}

/// A suite's compute is its cases' CPU at the service's memory, added
/// up: what a publish charges; the verdicts are run_cases's.
#[tokio::test]
async fn the_board_s_cases_measure_their_compute() {
    let (results, compute) =
        clax_pack_run::run_cases_metered(&sandbox(), &board(), &[], &[], None).await;
    assert_eq!(verdicts(&results).len(), 2, "{results:#?}");
    assert!(compute > 0, "{compute}");
    let one = clax_pack_run::run_cases_metered(
        &sandbox(),
        &board(),
        &[],
        &["move-to-doing".to_string()],
        None,
    )
    .await;
    assert_eq!(one.0.len(), 1);
    assert!(one.1 > 0, "{}", one.1);
}

#[tokio::test]
async fn the_board_s_cases_pass() {
    let results = run_cases(&sandbox(), &board(), &[], &[]).await;
    assert_eq!(
        verdicts(&results),
        [
            ("move-archived", Status::Passed),
            ("move-to-doing", Status::Passed)
        ],
        "{results:#?}"
    );
}

#[tokio::test]
async fn cases_are_selected_by_name() {
    let results = run_cases(&sandbox(), &board(), &[], &["move-to-doing".to_string()]).await;
    assert_eq!(verdicts(&results), [("move-to-doing", Status::Passed)]);
}

/// An eval (Pack API 1.1) runs a model: the library tests run without it,
/// and naming it runs nothing.
#[tokio::test]
async fn an_eval_is_not_a_library_test() {
    let mut files = edited(
        board_files(),
        "packs/board/pack.json",
        r#""clax_pack": "1.0""#,
        r#""clax_pack": "1.1""#,
    );
    files.insert(
        "packs/board/cases/groom.json".into(),
        br#"{"eval": "board/groomer", "request": {"ask": "Tidy."}, "expect": {}}"#.to_vec(),
    );
    let pack = valid(&files);
    assert!(pack.cases["groom"].eval().is_some());
    let results = run_cases(&sandbox(), &pack, &[], &[]).await;
    assert_eq!(
        verdicts(&results),
        [
            ("move-archived", Status::Passed),
            ("move-to-doing", Status::Passed)
        ],
        "{results:#?}"
    );
    assert!(
        run_cases(&sandbox(), &pack, &[], &["groom".to_string()])
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_library_that_reads_outside_needs_is_refused_forbidden() {
    let files = edited(
        board_files(),
        "packs/board/pack.json",
        r#""read": ["cards", "columns"]"#,
        r#""read": ["cards"]"#,
    );
    let files = with_case(
        files,
        "move-forbidden",
        SEED,
        "Doing",
        r#"{"error": "forbidden", "documents": "unchanged"}"#,
    );
    let results = run_cases(&sandbox(), &valid(&files), &[], &[]).await;
    assert_eq!(
        verdicts(&results),
        [
            ("move-archived", Status::Passed),
            ("move-forbidden", Status::Passed),
            ("move-to-doing", Status::Failed)
        ],
        "{results:#?}"
    );
    let (_, verdict, observed) = &results[2];
    let (code, message) = observed.outcome.as_ref().unwrap_err();
    assert_eq!(code, "forbidden");
    assert!(
        message.contains("`columns` is outside the pack's needs"),
        "{message}"
    );
    let why = verdict.why.as_deref().unwrap();
    assert!(
        why.starts_with(r#"expected result {"#) && why.contains("got error forbidden: "),
        "{why}"
    );
}

#[tokio::test]
async fn a_case_whose_documents_differ_reports_the_difference() {
    let files = edited(
        board_files(),
        "packs/board/cases/move-to-doing.json",
        r#""wip_limit": 2, "revision": 1"#,
        r#""wip_limit": 2, "revision": 2"#,
    );
    let results = run_cases(
        &sandbox(),
        &valid(&files),
        &[],
        &["move-to-doing".to_string()],
    )
    .await;
    let (_, verdict, _) = &results[0];
    assert_eq!(verdict.status, Status::Failed);
    assert_eq!(
        verdict.why.as_deref(),
        Some("the documents differ from those expected")
    );
    assert!(verdict.documents.missing.is_empty());
    assert!(verdict.documents.unexpected.is_empty());
    assert_eq!(verdict.documents.differ.len(), 1);
    let differ = &verdict.documents.differ[0];
    assert_eq!(differ.path, "columns/Doing");
    assert_eq!(differ.expected["revision"], json!(2));
    assert_eq!(differ.got["revision"], json!(1));
}

#[tokio::test]
async fn the_store_is_unchanged_after_a_refused_call() {
    // Doing is full: the move throws wip_limit before its batch.
    let full = SEED.replace(r#""wip_limit": 2"#, r#""wip_limit": 1"#);
    let files = with_case(
        board_files(),
        "move-full",
        &full,
        "Doing",
        r#"{"error": "wip_limit", "documents": "unchanged"}"#,
    );
    // A move that lands, in a case that claims the store unchanged, fails
    // on the documents: the card moved and the column's revision raised.
    let files = with_case(
        files,
        "move-claims-nothing-written",
        SEED,
        "Doing",
        r#"{"result": {"id": "c1", "title": "Write the spec", "column": "Doing"}, "documents": "unchanged"}"#,
    );
    let results = run_cases(&sandbox(), &valid(&files), &[], &[]).await;
    assert_eq!(
        verdicts(&results),
        [
            ("move-archived", Status::Passed),
            ("move-claims-nothing-written", Status::Failed),
            ("move-full", Status::Passed),
            ("move-to-doing", Status::Passed)
        ],
        "{results:#?}"
    );
    let differ: Vec<&str> = results[1]
        .1
        .documents
        .differ
        .iter()
        .map(|d| d.path.as_str())
        .collect();
    assert_eq!(differ, ["cards/c1", "columns/Doing"]);
}

/// A CPU clock whose every reading is a millisecond later than the one
/// before.
struct Tick;
struct TickMeter(std::cell::Cell<u32>);

impl CpuClock for Tick {
    fn start(&self) -> Box<dyn CpuMeter> {
        Box::new(TickMeter(std::cell::Cell::new(0)))
    }
}

impl CpuMeter for TickMeter {
    fn elapsed(&self) -> Duration {
        self.0.set(self.0.get() + 1);
        Duration::from_millis(u64::from(self.0.get()))
    }
}

#[tokio::test]
async fn a_case_out_of_cpu_is_run_once_more_and_inconclusive() {
    let pack = tiny(&lib("while (true) {}", "return 1;", "return null;"));
    // Running out of CPU is provider_error (8.8), and a case that expects
    // it is still not decided (7.3).
    let case = LibraryTest {
        test: "t.any".into(),
        documents: Default::default(),
        args: vec![],
        outcome: Outcome::Error("provider_error".into()),
        after: None,
    };
    // Each attempt in a fresh service.
    let sandbox = Counting::over(sandbox().with_clock(Arc::new(Tick)));
    let limits = LibraryLimits(Limits {
        cpu_ms: 1,
        ..Limits::default()
    });
    let observed = run_case(&sandbox, &pack, &[], &case, limits).await;
    assert_eq!(sandbox.services(), 2);
    assert_eq!(
        observed.inconclusive.as_deref(),
        Some("ran out of CPU (1 ms) twice")
    );
    let verdict = clax_pack::judge_case(&case, &observed);
    assert_eq!(verdict.status, Status::Inconclusive);
}

#[tokio::test]
async fn a_case_s_logs_are_kept() {
    let pack = tiny(&lib(
        "console.log(\"moving\", x);\nreturn x;",
        "return 1;",
        "return null;",
    ));
    let case = LibraryTest {
        test: "t.any".into(),
        documents: Default::default(),
        args: vec![json!({"a": 1})],
        outcome: Outcome::Result(json!({"a": 1})),
        after: Some(clax_pack::Documents::Unchanged),
    };
    let observed = run_case(&sandbox(), &pack, &[], &case, LibraryLimits::default()).await;
    assert_eq!(observed.logs, [r#"moving {"a":1}"#]);
    assert_eq!(observed.inconclusive, None);
    assert_eq!(
        clax_pack::judge_case(&case, &observed).status,
        Status::Passed
    );
}
