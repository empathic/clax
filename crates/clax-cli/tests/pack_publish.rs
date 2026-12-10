//! `clax publish` of a clax with packs (the Pack API reference, 9.1 and
//! 9.2), against a daemon of its own: a refusal for the packs' tests says
//! each case as `clax pack test` does, and `--json` gives the daemon's
//! whole error; a version whose pack waits for approval says which, at
//! which hash, and where it is approved.
use crate::common::Env;
use std::path::Path;

macro_rules! fixture {
    ($($path:literal),* $(,)?) => {
        &[$(($path, include_str!(concat!("../../clax-pack/fixtures/board/", $path)))),*]
    };
}

/// The Pack API reference's example clax, by path from its directory.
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

/// The example clax with a page, under `dir/site`, each of `edits` made
/// (a path, the text to replace in it and its replacement, once): the
/// directory.
fn board(dir: &Path, edits: &[(&str, &str, &str)]) -> std::path::PathBuf {
    let site = dir.join("site");
    let mut files: Vec<(&str, String)> =
        BOARD.iter().map(|(p, t)| (*p, (*t).to_string())).collect();
    files.push(("index.html", "<title>Board</title><p>board</p>".to_string()));
    for (path, text) in files {
        let text = edits
            .iter()
            .filter(|(p, _, _)| *p == path)
            .fold(text, |text, (_, from, to)| {
                assert!(text.contains(from), "{path} holds {from}");
                text.replacen(from, to, 1)
            });
        let to = site.join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    site
}

/// `clax publish` of the clax at `site`, with `json`: its exit status,
/// stdout and stderr.
fn publish(e: &Env, site: &Path, json: bool) -> (Option<i32>, String, String) {
    let mut c = e.cmd();
    c.args(["publish", "--port", "0", "--title", "Board", "--dir"])
        .arg(site)
        .arg(site.join("index.html"));
    if json {
        c.arg("--json");
    }
    let out = c.output().unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// The example's `needs.db.read` without `columns`: `move-to-doing`
/// reads a column and fails `forbidden`.
const NO_COLUMNS: (&str, &str, &str) = (
    "packs/board/pack.json",
    r#""read": ["cards", "columns"]"#,
    r#""read": ["cards"]"#,
);

#[test]
fn a_refusal_for_the_packs_tests_says_each_case() {
    let e = Env::new();
    let site = board(e.dir.path(), &[NO_COLUMNS]);
    let (code, out, err) = publish(&e, &site, false);
    assert_ne!(code, Some(0), "{out}{err}");
    assert_eq!(out, "");
    // After the line of the daemon's first start.
    assert!(
        err.ends_with(concat!(
            "error: tests_failed: packs/board: 1 of 2 tests failed (move-to-doing)\n",
            "FAIL board/move-to-doing: expected result {\"column\":\"Doing\",\"id\":\"c1\",\"title\":\"Write the spec\"}, ",
            "got error forbidden: the collection `columns` is outside the pack's needs: no pattern…\n",
            "  differs cards/c1: expected {\"column\":\"Doing\",\"title\":\"Write the spec\"}, got {\"column\":\"Backlog\",\"title\":\"Write the spec\"}\n",
            "  differs columns/Doing: expected {\"position\":1,\"revision\":1,\"wip_limit\":2}, got {\"position\":1,\"wip_limit\":2}\n",
        )),
        "{err}"
    );
    assert_eq!(err.matches("error: ").count(), 1, "{err}");
    // With --json, the daemon's whole error on stdout.
    let (code, out, _) = publish(&e, &site, true);
    assert_ne!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let error = &v["error"];
    assert_eq!(error["code"], "tests_failed", "{v}");
    let pack = &error["packs"][0];
    assert_eq!(
        (&pack["pack"], &pack["total"]),
        (&serde_json::json!("board"), &serde_json::json!(2)),
        "{v}"
    );
    let case = &pack["cases"][0];
    assert_eq!(case["name"], "move-to-doing", "{v}");
    assert_eq!(case["got"]["error"]["code"], "forbidden", "{v}");
    assert_eq!(case["documents"]["differ"][0]["path"], "cards/c1", "{v}");
    e.stop();
}

#[test]
fn a_version_whose_pack_waits_says_which_and_where() {
    let e = Env::new();
    let site = board(e.dir.path(), &[]);
    let waiting = format!(
        "Waiting for approval in Clax: the pack `board` at {HASH}. The person \
         approves the pack on the artifact's page in Clax: Review, on the bar that names the \
         packs that wait."
    );
    let (code, out, err) = publish(&e, &site, false);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.lines().any(|l| l == waiting), "{out}");
    let (code, out, err) = publish(&e, &site, true);
    assert_eq!(code, Some(0), "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["waiting"], waiting, "{v}");
    assert_eq!(
        v["packs_waiting"],
        serde_json::json!([{"name": "board", "hash": HASH}]),
        "{v}"
    );
    e.stop();
}
