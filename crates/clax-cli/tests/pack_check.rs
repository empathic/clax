//! `clax pack check` on the Pack API reference's example clax
//! (`crates/clax-pack/fixtures/board`) and on broken copies of it: it
//! reads a directory and writes text, with no Clax home and no daemon.
use assert_cmd::Command;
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
    "packs/board/docs.js",
    "packs/board/rules/wip.js",
];

const HASH: &str = "sha256:4807e783ba664ab146624035a99f57050999483df65ac94e19a0803de8298bb7";

/// `clax` with no environment at all: neither `HOME` nor `CLAX_HOME`
/// names a home, so nothing the command does can be in one.
fn clax() -> Command {
    let mut c = Command::new(crate::common::clax());
    c.env_clear();
    c
}

/// A scratch directory holding the example clax, with `edits` made: a
/// path and its new text, or `None` to remove the file.
fn board(edits: &[(&str, Option<&str>)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in BOARD {
        write(dir.path(), path, text);
    }
    for (path, text) in edits {
        match text {
            Some(t) => write(dir.path(), path, t),
            None => std::fs::remove_file(dir.path().join(path)).unwrap(),
        }
    }
    dir
}

fn write(dir: &Path, path: &str, text: &str) {
    let to = dir.join(path);
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, text).unwrap();
}

/// What `clax pack check` with `args` in `dir` exits with, prints and says.
fn run(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let out = clax()
        .current_dir(dir)
        .args(["pack", "check"])
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// The example with a carriage return in a module and its `clax.json`
/// declaring no `db` capability: two refusals, of two files.
fn broken() -> tempfile::TempDir {
    board(&[
        ("clax.json", Some("{\"packs\": [\"board\"]}\n")),
        ("packs/board/docs.js", Some("// The board's documents.\r\n")),
    ])
}

#[test]
fn the_example_is_valid_and_its_hash_is_said() {
    let dir = board(&[]);
    let said = run(dir.path(), &[]);
    assert_eq!(
        said,
        (
            Some(0),
            format!("board {HASH}\nPack API 1.0\n"),
            String::new()
        )
    );
    // The directory named, from elsewhere.
    let elsewhere = tempfile::tempdir().unwrap();
    let path = dir.path().to_str().unwrap();
    assert_eq!(run(elsewhere.path(), &[path]), said);

    let (code, out, err) = run(dir.path(), &["--json"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "ok": true,
            "pack_api": ["1.0"],
            "packs": [{"name": "board", "hash": HASH}],
            "refusals": [],
            "unread": 0,
        })
    );
}

#[test]
fn a_broken_pack_is_refused_with_each_reason() {
    let dir = broken();
    let (code, out, err) = run(dir.path(), &[]);
    assert_eq!(code, Some(1));
    assert_eq!(out, "Pack API 1.0\n");
    let lines: Vec<&str> = err.lines().collect();
    assert_eq!(lines.len(), 2, "{err}");
    assert!(
        lines[0].starts_with("error: packs/board/docs.js:1: not_text: "),
        "{err}"
    );
    assert!(
        lines[1].starts_with(
            "error: packs/board/pack.json#/needs/db: missing_capability: `needs.db` names collections"
        ),
        "{err}"
    );

    let (code, out, err) = run(dir.path(), &["--json"]);
    assert_eq!((code, err.as_str()), (Some(1), ""));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], false);
    assert_eq!(
        v["packs"],
        serde_json::json!([{"name": "board", "hash": null}])
    );
    let refusals: Vec<serde_json::Value> = v["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let mut r = r.clone();
            r.as_object_mut().unwrap().remove("message");
            r
        })
        .collect();
    assert_eq!(
        refusals,
        [
            serde_json::json!({"code": "not_text", "step": "B4", "file": "packs/board/docs.js", "line": 1}),
            serde_json::json!({"code": "missing_capability", "step": "C15", "file": "packs/board/pack.json", "pointer": "/needs/db"}),
        ]
    );
}

#[test]
fn a_line_of_a_file_is_said_after_its_path() {
    let lib = BOARD
        .iter()
        .find(|(p, _)| *p == "packs/board/lib.js")
        .unwrap()
        .1;
    let dir = board(&[(
        "packs/board/lib.js",
        Some(&format!("{lib}import {{ x }} from \"../notes/x.js\";\n")),
    )]);
    let (code, _, err) = run(dir.path(), &[]);
    assert_eq!(code, Some(1));
    let line = lib.lines().count() + 1;
    assert!(
        err.starts_with(&format!(
            "error: packs/board/lib.js:{line}: import_outside: `../notes/x.js` climbs out of the pack's directory"
        )),
        "{err}"
    );
}

#[test]
fn a_symbolic_link_in_a_pack_is_refused_and_not_followed() {
    let dir = board(&[("packs/board/docs.js", None)]);
    std::os::unix::fs::symlink(
        "../../../elsewhere.js",
        dir.path().join("packs/board/docs.js"),
    )
    .unwrap();
    let (code, out, err) = run(dir.path(), &[]);
    assert_eq!(code, Some(1));
    // The pack is refused, so no hash is said for it.
    assert_eq!(out, "Pack API 1.0\n");
    // Not followed: the imports of docs.js lead nowhere, and no module is
    // refused as unused while one is not read.
    assert_eq!(
        err.lines().collect::<Vec<_>>(),
        [
            "error: packs/board/docs.js: unexpected_file: a symbolic link, or another file that is not a regular file: a pack holds regular files only",
            "error: packs/board/lib.js:3: missing_module: `./docs.js` names `docs.js`, which is no module of the pack",
            "error: packs/board/rules/wip.js:3: missing_module: `../docs.js` names `docs.js`, which is no module of the pack",
        ],
    );
    let (code, out, _) = run(dir.path(), &["--json"]);
    assert_eq!(code, Some(1));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["packs"],
        serde_json::json!([{"name": "board", "hash": null}])
    );
    let steps: Vec<&str> = v["refusals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["step"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["B1", "E5", "E5"]);
}

/// A file over its limit is read only up to one byte past it, and
/// refused with its whole size.
#[test]
fn a_file_over_its_size_is_refused_with_its_size() {
    let big = format!("// {}\n", "x".repeat(65 * 1024));
    let dir = board(&[("packs/board/surface.d.ts", Some(&big))]);
    let (code, _, err) = run(dir.path(), &[]);
    assert_eq!(code, Some(1));
    assert_eq!(
        err.lines().collect::<Vec<_>>(),
        [format!(
            "error: packs/board/surface.d.ts: too_large: the file is {} bytes, and the limit is 65536",
            big.len()
        )],
    );
}

#[test]
fn a_directory_without_clax_json_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (code, out, err) = run(dir.path(), &[]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(
        err.starts_with("error: .: no clax.json: name a clax's directory"),
        "{err}"
    );
    let (code, out, err) = run(dir.path(), &["--json"]);
    assert_eq!((code, err.as_str()), (Some(1), ""));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["ok"], false);
    assert!(v["error"].as_str().unwrap().contains("no clax.json"));
}
