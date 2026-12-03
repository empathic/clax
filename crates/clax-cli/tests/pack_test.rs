//! `clax pack test` on the Pack API reference's example clax
//! (`crates/clax-pack/fixtures/board`) and on changed copies of it: it
//! reads a directory, runs the packs' cases in the sandbox and writes
//! text, with no Clax home and no daemon.
use assert_cmd::Command;
use serde_json::json;
use std::path::Path;

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The example clax's files, by path from its directory.
const BOARD: &[(&str, &str)] = fixture![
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

const HASH: &str = "sha256:cf89c818baf895c740d247276018525cf23ffcdab0980aa8d245df974d017771";

/// `clax` with no environment at all: neither `HOME` nor `CLAX_HOME`
/// names a home, so nothing the command does can be in one.
fn clax() -> Command {
    let mut c = Command::new(crate::common::clax());
    c.env_clear();
    c
}

/// A scratch directory holding the example clax, with each of `edits`
/// made: a path, the text to replace in it and its replacement, once.
fn board(edits: &[(&str, &str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in BOARD {
        write(dir.path(), path, text);
    }
    for (path, from, to) in edits {
        let text = std::fs::read_to_string(dir.path().join(path)).unwrap();
        assert!(text.contains(from), "{path} holds {from}");
        write(dir.path(), path, &text.replacen(from, to, 1));
    }
    dir
}

fn write(dir: &Path, path: &str, text: &str) {
    let to = dir.join(path);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// What `clax pack test` with `args` in `dir` exits with, prints and says.
fn run(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = clax()
        .current_dir(dir)
        .args(["pack", "test"])
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// The example's `needs.db.read` without `columns`: `move-to-doing`
/// reads a column and is refused.
const NO_COLUMNS: (&str, &str, &str) = (
    "packs/board/pack.json",
    r#""read": ["cards", "columns"]"#,
    r#""read": ["cards"]"#,
);

#[test]
fn the_example_s_cases_pass() {
    let dir = board(&[]);
    assert_eq!(
        run(dir.path(), &[]),
        (
            Some(0),
            "ok board/move-archived\nok board/move-to-doing\n2 passed, 0 failed, 0 inconclusive\n"
                .to_string(),
            String::new()
        )
    );
}

#[test]
fn a_library_that_reads_outside_needs_fails_forbidden() {
    let dir = board(&[NO_COLUMNS]);
    let (code, out, err) = run(dir.path(), &[]);
    assert_eq!((code, err.as_str()), (Some(1), ""));
    assert_eq!(
        out,
        concat!(
            "ok board/move-archived\n",
            "FAIL board/move-to-doing: expected result {\"column\":\"Doing\",\"id\":\"c1\",\"title\":\"Write the spec\"}, ",
            "got error forbidden: the collection `columns` is outside the pack's needs: no pattern…\n",
            // The refused move left the store as seeded.
            "  differs cards/c1: expected {\"column\":\"Doing\",\"title\":\"Write the spec\"}, got {\"column\":\"Backlog\",\"title\":\"Write the spec\"}\n",
            "  differs columns/Doing: expected {\"position\":1,\"revision\":1,\"wip_limit\":2}, got {\"position\":1,\"wip_limit\":2}\n",
            "1 passed, 1 failed, 0 inconclusive\n",
        )
    );
}

#[test]
fn a_case_with_other_documents_says_the_difference() {
    let dir = board(&[(
        "packs/board/cases/move-to-doing.json",
        r#""wip_limit": 2, "revision": 1"#,
        r#""wip_limit": 2, "revision": 2"#,
    )]);
    let (code, out, _) = run(dir.path(), &["--case", "move-to-doing"]);
    assert_eq!(code, Some(1));
    assert_eq!(
        out,
        "FAIL board/move-to-doing: the documents differ from those expected\n  \
         differs columns/Doing: expected {\"position\":1,\"revision\":2,\"wip_limit\":2}, got {\"position\":1,\"revision\":1,\"wip_limit\":2}\n\
         0 passed, 1 failed, 0 inconclusive\n"
    );
}

#[test]
fn json_says_each_case() {
    let dir = board(&[NO_COLUMNS]);
    let (code, out, err) = run(dir.path(), &["--json"]);
    assert_eq!((code, err.as_str()), (Some(1), ""));
    let mut v: serde_json::Value = serde_json::from_str(&out).unwrap();
    // The hash is the changed pack's, and the message the store's.
    assert!(
        v["packs"][0]["hash"]
            .as_str()
            .unwrap()
            .starts_with("sha256:")
    );
    v["packs"][0]["hash"] = json!("h");
    let message = v["packs"][0]["cases"][1]["got"]["error"]["message"].take();
    assert!(message.as_str().unwrap().contains("columns"), "{message}");
    assert_eq!(
        v,
        json!({
            "ok": false,
            "packs": [{"name": "board", "hash": "h", "evals_skipped": [], "cases": [
                {
                    "name": "move-archived", "test": "board.move", "status": "passed",
                    "expected": {"error": "not_found"},
                    "got": {"error": {"code": "not_found", "message": "there is no card c1"}},
                    "documents": {"missing": [], "unexpected": [], "differ": []},
                    "logs": [],
                },
                {
                    "name": "move-to-doing", "test": "board.move", "status": "failed",
                    "expected": {"result": {"id": "c1", "title": "Write the spec", "column": "Doing"}},
                    "got": {"error": {"code": "forbidden", "message": null}},
                    "documents": {"missing": [], "unexpected": [], "differ": [
                        {
                            "path": "cards/c1",
                            "expected": {"title": "Write the spec", "column": "Doing"},
                            "got": {"title": "Write the spec", "column": "Backlog"},
                        },
                        {
                            "path": "columns/Doing",
                            "expected": {"position": 1, "wip_limit": 2, "revision": 1},
                            "got": {"position": 1, "wip_limit": 2},
                        },
                    ]},
                    "logs": [],
                },
            ]}],
            "passed": 1, "failed": 1, "inconclusive": 0,
        })
    );
    // The example as it is: every case passed, with its own hash.
    let (code, out, _) = run(board(&[]).path(), &["--json"]);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], json!(true));
    assert_eq!(v["packs"][0]["hash"], json!(HASH));
    assert_eq!((&v["passed"], &v["failed"]), (&json!(2), &json!(0)));
}

#[test]
fn case_selects_by_name_or_pack_and_name() {
    let dir = board(&[]);
    for name in ["move-archived", "board/move-archived"] {
        assert_eq!(
            run(dir.path(), &["--case", name]),
            (
                Some(0),
                "ok board/move-archived\n1 passed, 0 failed, 0 inconclusive\n".to_string(),
                String::new()
            ),
            "{name}"
        );
    }
}

#[test]
fn an_unknown_case_names_the_cases_there_are() {
    let dir = board(&[]);
    let (code, out, err) = run(dir.path(), &["--case", "move-nowhere"]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert_eq!(
        err,
        "error: no case `move-nowhere`: the cases are board/move-archived, board/move-to-doing\n"
    );
    let (code, out, err) = run(dir.path(), &["--case", "move-nowhere", "--json"]);
    assert_eq!((code, err.as_str()), (Some(1), ""));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], json!(false));
    assert!(v["error"].as_str().unwrap().starts_with("no case"));
}

/// The reference's eval `groom-backlog` (7.7) added to the example, on
/// Pack API 1.1.
fn board_with_an_eval() -> tempfile::TempDir {
    let dir = board(&[(
        "packs/board/pack.json",
        r#""clax_pack": "1.0""#,
        r#""clax_pack": "1.1""#,
    )]);
    write(
        dir.path(),
        "packs/board/cases/groom-backlog.json",
        r#"{"eval": "board/groomer", "request": {"ask": "Tidy the backlog."},
            "fixture": {"file": "fixtures/backlog.json"},
            "expect": {"result": {"moved": {"min": 1}}},
            "trials": 5, "pass": 4, "tiers": ["quick"]}"#,
    );
    write(
        dir.path(),
        "packs/board/cases/fixtures/backlog.json",
        r#"{"cards": {"c1": {"title": "Done: spec", "column": "Backlog"}}}"#,
    );
    dir
}

const EVAL_WORDS: &str = "board/groom-backlog is an eval, which runs a model: `clax pack test` \
    runs library tests only (evals are run by `clax pack eval`)";

#[test]
fn an_eval_is_said_and_not_run() {
    let dir = board_with_an_eval();
    assert_eq!(
        run(dir.path(), &[]),
        (
            Some(0),
            format!(
                "ok board/move-archived\nok board/move-to-doing\nskip {EVAL_WORDS}\n\
                 2 passed, 0 failed, 0 inconclusive\n"
            ),
            String::new()
        )
    );
    let (code, out, _) = run(dir.path(), &["--json"]);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["packs"][0]["evals_skipped"],
        json!(["groom-backlog"]),
        "{v}"
    );
    // Named, it is not run, and the command says why.
    for name in ["groom-backlog", "board/groom-backlog"] {
        assert_eq!(
            run(dir.path(), &["--case", name]),
            (
                Some(1),
                String::new(),
                format!("error: no case to run: {EVAL_WORDS}\n")
            ),
            "{name}"
        );
    }
}

#[test]
fn a_clax_check_refuses_is_reported_as_check_reports_it() {
    let dir = board(&[("clax.json", r#""capabilities": {"db": {}}, "#, "")]);
    let tested = run(dir.path(), &[]);
    let checked = {
        let out = clax()
            .current_dir(dir.path())
            .args(["pack", "check"])
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    };
    assert_eq!(tested, checked);
    assert_eq!(tested.0, Some(1));
    assert!(tested.2.contains("missing_capability"), "{}", tested.2);
}

/// The command leaves a home alone when one is named, and needs none.
#[test]
fn no_home_is_read_or_made_and_no_daemon_started() {
    let dir = board(&[]);
    let home = dir.path().join("home");
    let out = clax()
        .current_dir(dir.path())
        .env("HOME", &home)
        .env("CLAX_HOME", home.join("ax"))
        .args(["pack", "test"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(!home.exists(), "a home was made");
}

#[test]
fn a_pack_with_no_cases_says_so_and_counts_nothing() {
    let dir = board(&[]);
    std::fs::remove_dir_all(dir.path().join("packs/board/cases")).unwrap();
    assert_eq!(
        run(dir.path(), &[]),
        (
            Some(0),
            "board: no cases\n0 passed, 0 failed, 0 inconclusive\n".to_string(),
            String::new()
        )
    );
}
