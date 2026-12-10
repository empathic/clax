//! Evals (section 7.7, Pack API 1.1): the reference's example read in a
//! pack that names 1.1, a pack that names 1.0 checked and hashed exactly
//! as before, and each refusal of an eval.

use super::refusals::{Edit, P, bytes, file, row, run, set, want};
use super::{REFERENCE, board, check, found, manifest_with, pointer};
use crate::{Matcher, PageReply, Place, Settings};
use serde_json::json;
use std::collections::BTreeMap;

const EVAL: &str = "cases/groom-backlog.json";
const FIXTURE: &str = "cases/fixtures/backlog.json";

/// The fenced blocks of section 7.7 under a heading that names a file of
/// the board pack: the file's path from the clax's root and its text.
fn section_7_7() -> BTreeMap<String, String> {
    let start = REFERENCE.find("### 7.7 Evals (1.1)").expect("section 7.7");
    let end = REFERENCE[start..].find("\n## 8.").expect("section 8") + start;
    let mut out = BTreeMap::new();
    let mut heading = None;
    let mut lines = REFERENCE[start..end].lines();
    while let Some(line) = lines.next() {
        if let Some(h) = line.strip_prefix("#### ") {
            heading = h
                .strip_prefix('`')
                .and_then(|h| h.strip_suffix('`'))
                .filter(|h| h.starts_with("packs/board/"))
                .map(str::to_string);
        } else if line.starts_with("```") {
            let mut text = String::new();
            for inner in lines.by_ref() {
                if inner == "```" {
                    break;
                }
                text.push_str(inner);
                text.push('\n');
            }
            if let Some(h) = heading.take() {
                out.insert(h, text);
            }
        }
    }
    out
}

/// The edits that make the example clax a 1.1 one with section 7.7's
/// eval and its fixture.
fn v11() -> Vec<Edit> {
    let mut edits = vec![set(
        &file("pack.json"),
        &manifest_with("\"1.0\"", "\"1.1\""),
    )];
    for (path, text) in section_7_7() {
        edits.push(set(&path, &text));
    }
    edits
}

/// [`v11`], then `more`.
fn v11_with(more: Vec<Edit>) -> Vec<Edit> {
    let mut edits = v11();
    edits.extend(more);
    edits
}

/// The example clax with `edits`.
fn files_with(edits: Vec<Edit>) -> BTreeMap<String, Vec<u8>> {
    let mut files = board();
    for (path, text) in edits {
        match text {
            Some(t) => files.insert(path, t),
            None => files.remove(&path),
        };
    }
    files
}

#[test]
fn the_reference_s_eval_reads_in_a_1_1_pack() {
    assert_eq!(
        section_7_7().keys().collect::<Vec<_>>(),
        [&format!("{P}{FIXTURE}"), &format!("{P}{EVAL}")]
    );
    let report = check(&files_with(v11()), &Settings::default());
    assert!(report.ok(), "{:#?}", report.refusals);
    let pack = &report.valid[0];
    // The library tests are read as before.
    assert_eq!(
        pack.cases["move-archived"].test().unwrap().test,
        "board.move"
    );
    let eval = pack.cases["groom-backlog"].eval().expect("an eval");
    assert_eq!(eval.agent, "board/groomer");
    assert_eq!(eval.request, json!({"ask": "Tidy the backlog."}));
    assert_eq!(eval.fixture_file.as_deref(), Some(FIXTURE));
    assert_eq!(eval.fixture["cards"].len(), 9);
    assert_eq!(
        serde_json::Value::Object(eval.fixture["columns"]["Doing"].clone()),
        json!({"position": 1, "wip_limit": 2})
    );
    assert_eq!(eval.page.len(), 1);
    assert_eq!(eval.page[0].op, "board.selection");
    assert_eq!(eval.page[0].args, None);
    assert_eq!(eval.page[0].reply, PageReply::Answer(json!([])));
    assert_eq!(
        eval.expect.result,
        Some(Matcher::Members(BTreeMap::from([(
            "moved".to_string(),
            Matcher::Bound {
                min: Some(1.into()),
                max: None
            }
        )])))
    );
    assert_eq!(eval.expect.documents.len(), 1);
    assert_eq!(eval.expect.documents[0].collection, "cards");
    assert_eq!(
        serde_json::Value::Object(eval.expect.documents[0].filter.clone()),
        json!({"column": "Backlog"})
    );
    assert_eq!(eval.expect.documents[0].count, 7);
    assert_eq!(eval.expect.never.len(), 1);
    assert!(eval.expect.never[0].matches("board.archive"));
    assert!(eval.expect.always.is_empty());
    assert_eq!(eval.expect.max_steps, Some(6));
    assert_eq!((eval.trials, eval.pass), (5, 4));
    assert_eq!(eval.tiers, ["quick", "default"]);
}

/// An eval's defaults: one trial that must pass, at `default`, on an
/// empty store, with the page answering nothing.
#[test]
fn an_eval_s_defaults() {
    let report = check(
        &files_with(v11_with(vec![
            set(
                &file(EVAL),
                r#"{"eval": "board/groomer", "request": {"ask": "Go."}, "expect": {}}"#,
            ),
            (format!("{P}{FIXTURE}"), None),
        ])),
        &Settings::default(),
    );
    assert!(report.ok(), "{:#?}", report.refusals);
    let eval = report.valid[0].cases["groom-backlog"].eval().unwrap();
    assert_eq!((eval.trials, eval.pass), (1, 1));
    assert_eq!(eval.tiers, ["default"]);
    assert!(eval.fixture.is_empty() && eval.fixture_file.is_none() && eval.page.is_empty());
}

/// A pack that names 1.0 is checked and hashed exactly as before 1.1:
/// the example's hash is the one section 12 lists, and an eval and its
/// fixture are refused as 1.0 refuses them.
#[test]
fn a_1_0_pack_is_checked_and_hashed_as_before() {
    let report = check(&board(), &Settings::default());
    assert!(report.ok(), "{:#?}", report.refusals);
    assert_eq!(
        report.valid[0].hash.to_string(),
        "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771"
    );
    let mut edits = v11();
    edits.remove(0);
    assert_eq!(
        found(&files_with(edits), &Settings::default()),
        vec![
            (
                "unexpected_file".to_string(),
                format!("{P}{FIXTURE}"),
                Place::Whole
            ),
            (
                "reserved_field".to_string(),
                format!("{P}{EVAL}"),
                pointer("/eval")
            ),
        ]
    );
    // A pack whose `pack.json` is refused has no version: its fixture
    // files are refused as 1.0 refuses them.
    let mut edits = v11();
    edits[0] = set(&file("pack.json"), "{");
    let got = found(&files_with(edits), &Settings::default());
    assert!(
        got.contains(&(
            "unexpected_file".to_string(),
            format!("{P}{FIXTURE}"),
            Place::Whole
        )),
        "{got:?}"
    );
}

/// A Clax that speaks 1.0 to 1.1 refuses 1.2, naming what it has.
#[test]
fn a_later_minor_is_refused_naming_1_1() {
    let report = check(
        &files_with(vec![set(
            &file("pack.json"),
            &manifest_with("\"1.0\"", "\"1.2\""),
        )]),
        &Settings::default(),
    );
    let r = &report.refusals[0];
    assert_eq!(r.code.as_str(), "unsupported_version");
    assert!(
        r.message.contains("which has 1.1 of major 1"),
        "{}",
        r.message
    );
}

/// The eval file `text` in the 1.1 example, and what it is refused with.
fn erow(what: &'static str, text: &str, code: &'static str, at: Place) -> super::refusals::Row {
    row(
        what,
        v11_with(vec![set(&file(EVAL), text)]),
        vec![want(code, file(EVAL), at)],
    )
}

/// An eval with `members` (a JSON object's members, written out) beside
/// an agent and a request that hold.
fn eval_with(members: &str) -> String {
    format!(
        r#"{{"eval": "board/groomer", "request": {{"ask": "Go."}}, "fixture": {{"file": "fixtures/backlog.json"}}, {members}}}"#
    )
}

#[test]
fn an_eval_s_refusals() {
    let e = |m: &str| eval_with(m);
    run(vec![
        erow(
            "H2: a replay in an eval",
            &e(r#""expect": {}, "replay": 1"#),
            "reserved_field",
            pointer("/replay"),
        ),
        erow(
            "H3: a library test's member",
            &e(r#""expect": {}, "args": []"#),
            "unknown_field",
            pointer("/args"),
        ),
        erow(
            "H3: expect.error",
            &e(r#""expect": {"error": "x"}"#),
            "unknown_field",
            pointer("/expect/error"),
        ),
        erow(
            "H3: a page answer's member",
            &e(r#""expect": {}, "page": [{"op": "board.selection", "answer": [], "note": 1}]"#),
            "unknown_field",
            pointer("/page/0/note"),
        ),
        erow(
            "H3: an assertion's member",
            &e(r#""expect": {"documents": [{"collection": "cards", "count": 1, "x": 1}]}"#),
            "unknown_field",
            pointer("/expect/documents/0/x"),
        ),
        erow(
            "H3: a member of cost.steps",
            &e(r#""expect": {"cost": {"steps": {"min": 1}}}"#),
            "unknown_field",
            pointer("/expect/cost/steps/min"),
        ),
        erow(
            "H3: a member of calls",
            &e(r#""expect": {"calls": {"sometimes": []}}"#),
            "unknown_field",
            pointer("/expect/calls/sometimes"),
        ),
        erow(
            "H4: no request",
            r#"{"eval": "board/groomer", "expect": {}}"#,
            "missing_field",
            pointer(""),
        ),
        erow(
            "H4: no expect",
            r#"{"eval": "board/groomer", "request": {"ask": "Go."}}"#,
            "missing_field",
            pointer(""),
        ),
        erow(
            "H4: a page answer with no op",
            &e(r#""expect": {}, "page": [{"answer": []}]"#),
            "missing_field",
            pointer("/page/0"),
        ),
        erow(
            "H4: a page answer with neither answer nor error",
            &e(r#""expect": {}, "page": [{"op": "board.selection"}]"#),
            "missing_field",
            pointer("/page/0"),
        ),
        erow(
            "H4: an assertion with no count",
            &e(r#""expect": {"documents": [{"collection": "cards"}]}"#),
            "missing_field",
            pointer("/expect/documents/0"),
        ),
        erow(
            "H5: an agent's name without its pack",
            r#"{"eval": "groomer", "request": {}, "expect": {}}"#,
            "invalid_field",
            pointer("/eval"),
        ),
        erow(
            "H5: a request of null",
            r#"{"eval": "board/groomer", "request": null, "expect": {}}"#,
            "invalid_field",
            pointer("/request"),
        ),
        erow(
            "H5: both answer and error",
            &e(r#""expect": {}, "page": [{"op": "board.selection", "answer": [], "error": "x"}]"#),
            "invalid_field",
            pointer("/page/0"),
        ),
        erow(
            "H5: an error that is no code",
            &e(r#""expect": {}, "page": [{"op": "board.selection", "error": "No"}]"#),
            "invalid_field",
            pointer("/page/0/error"),
        ),
        erow(
            "H5: pass above trials",
            &e(r#""expect": {}, "trials": 2, "pass": 3"#),
            "invalid_field",
            pointer("/pass"),
        ),
        erow(
            "H5: no trial",
            &e(r#""expect": {}, "trials": 0"#),
            "invalid_field",
            pointer("/trials"),
        ),
        erow(
            "H5: no tier",
            &e(r#""expect": {}, "tiers": []"#),
            "invalid_field",
            pointer("/tiers"),
        ),
        erow(
            "H5: a tier that is no tier's name",
            &e(r#""expect": {}, "tiers": ["Quick"]"#),
            "invalid_field",
            pointer("/tiers/0"),
        ),
        erow(
            "H5: a tier twice",
            &e(r#""expect": {}, "tiers": ["quick", "quick"]"#),
            "duplicate_entry",
            pointer("/tiers/1"),
        ),
        erow(
            "H5: a bound that is not a number",
            &e(r#""expect": {"result": {"moved": {"min": "1"}}}"#),
            "invalid_field",
            pointer("/expect/result/moved/min"),
        ),
        erow(
            "H5: min above max",
            &e(r#""expect": {"result": {"min": 2, "max": 1}}"#),
            "invalid_field",
            pointer("/expect/result"),
        ),
        erow(
            "H5: equals beside another member",
            &e(r#""expect": {"result": {"equals": 1, "moved": []}}"#),
            "invalid_field",
            pointer("/expect/result"),
        ),
        erow(
            "H5: documents as a whole store",
            &e(r#""expect": {"documents": {"cards": {}}}"#),
            "invalid_field",
            pointer("/expect/documents"),
        ),
        erow(
            "H5: a count below zero",
            &e(r#""expect": {"documents": [{"collection": "cards", "count": -1}]}"#),
            "invalid_field",
            pointer("/expect/documents/0/count"),
        ),
        erow(
            "H5: steps.max of 0",
            &e(r#""expect": {"cost": {"steps": {"max": 0}}}"#),
            "invalid_field",
            pointer("/expect/cost/steps/max"),
        ),
        erow(
            "H5: a pattern that does not parse",
            &e(r#""expect": {"calls": {"never": ["board..move"]}}"#),
            "invalid_pattern",
            pointer("/expect/calls/never/0"),
        ),
        erow(
            "H5: a pattern twice",
            &e(r#""expect": {"calls": {"always": ["board.move", "board.move"]}}"#),
            "duplicate_entry",
            pointer("/expect/calls/always/1"),
        ),
        erow(
            "H8: an assertion's collection",
            &e(r#""expect": {"documents": [{"collection": "cards/c1", "count": 1}]}"#),
            "invalid_path",
            pointer("/expect/documents/0/collection"),
        ),
        row(
            "H8: an inline fixture's collection",
            v11_with(vec![
                set(
                    &file(EVAL),
                    r#"{"eval": "board/groomer", "request": {"ask": "Go."}, "fixture": {"cards/c1": {}}, "expect": {}}"#,
                ),
                (format!("{P}{FIXTURE}"), None),
            ]),
            vec![want(
                "invalid_path",
                file(EVAL),
                pointer("/fixture/cards~1c1"),
            )],
        ),
        row(
            "H9: an inline fixture's body",
            v11_with(vec![
                set(
                    &file(EVAL),
                    r#"{"eval": "board/groomer", "request": {"ask": "Go."}, "fixture": {"cards": {"c1": 5}}, "expect": {}}"#,
                ),
                (format!("{P}{FIXTURE}"), None),
            ]),
            vec![want(
                "invalid_document",
                file(EVAL),
                pointer("/fixture/cards/c1"),
            )],
        ),
        erow(
            "H10: a page answer's args",
            &e(r#""expect": {}, "page": [{"op": "board.ask", "args": [1], "answer": "yes"}]"#),
            "invalid_args",
            pointer("/page/0/args"),
        ),
        erow(
            "H11: a page answer of the wrong type",
            &e(r#""expect": {}, "page": [{"op": "board.selection", "answer": "c1"}]"#),
            "invalid_result",
            pointer("/page/0/answer"),
        ),
        erow(
            "H13: no such agent",
            r#"{"eval": "board/nobody", "request": {"ask": "Go."}, "fixture": {"file": "fixtures/backlog.json"}, "expect": {}}"#,
            "unknown_agent",
            pointer("/eval"),
        ),
        erow(
            "H13: another pack's agent",
            r#"{"eval": "other/groomer", "request": {"ask": "Go."}, "fixture": {"file": "fixtures/backlog.json"}, "expect": {}}"#,
            "unknown_agent",
            pointer("/eval"),
        ),
        erow(
            "H14: a request the kind does not take",
            r#"{"eval": "board/groomer", "request": {}, "fixture": {"file": "fixtures/backlog.json"}, "expect": {}}"#,
            "invalid_request",
            pointer("/request"),
        ),
        erow(
            "H15: an operation the library answers",
            &e(r#""expect": {}, "page": [{"op": "board.move", "answer": {}}]"#),
            "not_page_operation",
            pointer("/page/0/op"),
        ),
        erow(
            "H15: no such operation",
            &e(r#""expect": {}, "page": [{"op": "board.nothing", "answer": 1}]"#),
            "not_page_operation",
            pointer("/page/0/op"),
        ),
        row(
            "H16: a fixture's file outside fixtures/",
            v11_with(vec![set(
                &file(EVAL),
                r#"{"eval": "board/groomer", "request": {"ask": "Go."}, "fixture": {"file": "backlog.json"}, "expect": {}}"#,
            )]),
            vec![want(
                "invalid_reference",
                file(EVAL),
                pointer("/fixture/file"),
            )],
        ),
        row(
            "H16: a fixture's file that is not there",
            v11_with(vec![set(
                &file(EVAL),
                r#"{"eval": "board/groomer", "request": {"ask": "Go."}, "fixture": {"file": "fixtures/none.json"}, "expect": {}}"#,
            )]),
            vec![want(
                "missing_reference",
                file(EVAL),
                pointer("/fixture/file"),
            )],
        ),
        row(
            "H16: a fixture's file that is no store",
            v11_with(vec![set(&file(FIXTURE), "{\"cards\": [1]}\n")]),
            vec![want(
                "invalid_document",
                file(EVAL),
                pointer("/fixture/file"),
            )],
        ),
        row(
            "I1: a fixture no eval names",
            v11_with(vec![set(&file("cases/fixtures/spare.json"), "{}\n")]),
            vec![want(
                "unexpected_file",
                file("cases/fixtures/spare.json"),
                Place::Whole,
            )],
        ),
        row(
            "B5: a fixture's file of a 1.1 pack is held to the text rules",
            v11_with(vec![bytes(&file(FIXTURE), b"{}\r\n")]),
            vec![want("not_text", file(FIXTURE), Place::Line(1))],
        ),
    ]);
}

/// A library test of a 1.1 pack is read as 1.0 reads one, but that what
/// 1.1 gives evals is unknown to it, not reserved.
#[test]
fn a_library_test_of_a_1_1_pack() {
    let c = file("cases/extra.json");
    let t = r#""test": "board.move""#;
    let trow = |what, text: String, code, at: Place| {
        row(
            what,
            v11_with(vec![set(&c, &text)]),
            vec![want(code, c.clone(), at)],
        )
    };
    run(vec![
        trow(
            "H2: a script is still reserved",
            format!(r#"{{{t}, "script": [], "expect": {{"result": 1}}}}"#),
            "reserved_field",
            pointer("/script"),
        ),
        trow(
            "H3: trials, an eval's, in a test",
            format!(r#"{{{t}, "trials": 1, "expect": {{"result": 1}}}}"#),
            "unknown_field",
            pointer("/trials"),
        ),
        trow(
            "H3: calls, an eval's, in a test's expect",
            format!(r#"{{{t}, "expect": {{"result": 1, "calls": {{}}}}}}"#),
            "unknown_field",
            pointer("/expect/calls"),
        ),
        trow(
            "H5: assertions as a test's documents",
            format!(r#"{{{t}, "expect": {{"result": 1, "documents": []}}}}"#),
            "invalid_field",
            pointer("/expect/documents"),
        ),
    ]);
}
