//! `clax publish` of a clax with packs (the Pack API reference, 9.1 and
//! 9.2), against a daemon of its own: a refusal for the packs' tests says
//! each case as `clax pack test` does, and `--json` gives the daemon's
//! whole error; a version that carries a pack says nothing of it: a new
//! run binds the pack once the version is current.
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
fn a_version_with_a_pack_says_nothing_waits() {
    let e = Env::new();
    let site = board(e.dir.path(), &[]);
    let (code, out, err) = publish(&e, &site, false);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(!out.contains("Waiting"), "{out}");
    let (code, out, err) = publish(&e, &site, true);
    assert_eq!(code, Some(0), "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["waiting"], serde_json::Value::Null, "{v}");
    assert!(v.get("packs_waiting").is_none(), "{v}");
    e.stop();
}

/// `clax publish` of the clax at `site` over artifact `id`, with `extra`
/// arguments and `--json`: its exit status and stdout.
fn update(e: &Env, site: &Path, id: &str, extra: &[&str]) -> (Option<i32>, serde_json::Value) {
    let mut c = e.cmd();
    c.args(["publish", "--port", "0", "--json", "--id", id, "--dir"])
        .arg(site)
        .args(extra)
        .arg(site.join("index.html"));
    let out = c.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    (
        out.status.code(),
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}")),
    )
}

/// An update whose pack changed is checked as a candidate: `clax publish`
/// waits and says what its checks ran; with `--no-wait` it prints the
/// candidate at once, published after.
#[test]
fn an_update_through_a_candidate_says_its_checks_or_with_no_wait_its_candidate() {
    let e = Env::new();
    let site = board(e.dir.path(), &[]);
    let (code, out, err) = publish(&e, &site, true);
    assert_eq!(code, Some(0), "{out}{err}");
    let id = serde_json::from_str::<serde_json::Value>(&out).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let lib = site.join("packs/board/lib.js");
    let text = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(&lib, format!("{text}\n// changed\n")).unwrap();
    let (code, v) = update(&e, &site, &id, &[]);
    assert_eq!(code, Some(0), "{v}");
    assert_eq!(v["version"], 2, "{v}");
    assert_eq!(v["checked"], "checked: 2 of 2 cases passed", "{v}");
    std::fs::write(&lib, format!("{text}\n// changed again\n")).unwrap();
    let (code, v) = update(&e, &site, &id, &["--no-wait"]);
    assert_eq!(code, Some(0), "{v}");
    assert!(v.get("version").is_none(), "{v}");
    assert_eq!(v["candidate"]["base"], 2, "{v}");
    assert!(v["candidate"]["url"].is_string(), "{v}");
    e.stop();
}
