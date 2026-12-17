//! Each refusal of section 9 that needs no surface, rule by rule: the
//! example clax with one change, and exactly what is refused, with its
//! code, file and place.

use super::check;
use super::{board, found, manifest_with, pointer, replaced, report};
use crate::{Place, Settings};
use std::collections::BTreeMap;

pub(super) const P: &str = "packs/board/";

/// One change to the example clax: a file's new text, or its removal.
pub(super) type Edit = (String, Option<Vec<u8>>);

pub(super) fn set(path: &str, text: &str) -> Edit {
    (path.to_string(), Some(text.as_bytes().to_vec()))
}

pub(super) fn bytes(path: &str, b: &[u8]) -> Edit {
    (path.to_string(), Some(b.to_vec()))
}

pub(super) fn del(path: &str) -> Edit {
    (path.to_string(), None)
}

pub(super) fn file(rel: &str) -> String {
    format!("{P}{rel}")
}

/// A refusal as a row of the tables below: code, file, place.
pub(super) type Want = (&'static str, String, Place);

pub(super) fn want(code: &'static str, file: impl Into<String>, at: Place) -> Want {
    (code, file.into(), at)
}

pub(super) struct Row {
    what: &'static str,
    edits: Vec<Edit>,
    settings: Settings,
    want: Vec<Want>,
}

pub(super) fn row(what: &'static str, edits: Vec<Edit>, want: Vec<Want>) -> Row {
    Row {
        what,
        edits,
        settings: Settings::default(),
        want,
    }
}

pub(super) fn row_under(
    what: &'static str,
    settings: Settings,
    edits: Vec<Edit>,
    want: Vec<Want>,
) -> Row {
    Row {
        what,
        edits,
        settings,
        want,
    }
}

pub(super) fn run(rows: Vec<Row>) {
    for r in rows {
        let mut files = board();
        for (path, text) in r.edits {
            match text {
                Some(t) => files.insert(path, t),
                None => files.remove(&path),
            };
        }
        let got = found(&files, &r.settings);
        let want: Vec<(String, String, Place)> = r
            .want
            .into_iter()
            .map(|(c, f, p)| (c.to_string(), f, p))
            .collect();
        assert_eq!(got, want, "{}", r.what);
    }
}

pub(super) fn settings(f: impl FnOnce(&mut Settings)) -> Settings {
    let mut s = Settings::default();
    f(&mut s);
    s
}

#[test]
fn the_clax() {
    run(vec![
        row(
            "clax.json is not JSON",
            vec![set("clax.json", "{")],
            vec![want("invalid_json", "clax.json", Place::Line(1))],
        ),
        row(
            "A1: packs is not an array",
            vec![set("clax.json", r#"{"packs": "board"}"#)],
            vec![want("invalid_field", "clax.json", pointer("/packs"))],
        ),
        row(
            "A1: a name is not a string",
            vec![set("clax.json", r#"{"packs": [1]}"#)],
            vec![want("invalid_field", "clax.json", pointer("/packs/0"))],
        ),
        row(
            "A2: a pack listed twice",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "packs": ["board", "board"]}"#,
            )],
            vec![want("duplicate_entry", "clax.json", pointer("/packs/1"))],
        ),
        row(
            "A3: a name that breaks the grammar",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "packs": ["board", "Board2"]}"#,
            )],
            vec![want("invalid_name", "clax.json", pointer("/packs/1"))],
        ),
        row(
            "A4: a pack with no directory",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "packs": ["board", "tasks"]}"#,
            )],
            vec![want("missing_pack", "packs/tasks", Place::Whole)],
        ),
        row(
            "A5: a directory not listed",
            vec![set("packs/extra/pack.json", "{}\n")],
            vec![want("unlisted_pack", "packs/extra", Place::Whole)],
        ),
        row(
            "A5: no clax.json lists nothing",
            vec![del("clax.json")],
            vec![want("unlisted_pack", "packs/board", Place::Whole)],
        ),
        row_under(
            "A6: more packs than the environment allows",
            settings(|s| s.packs = 0),
            vec![],
            vec![want("too_many_packs", "clax.json", pointer("/packs"))],
        ),
        row(
            "B1: a file directly under packs/",
            vec![set("packs/README.md", "x\n")],
            vec![want("unexpected_file", "packs/README.md", Place::Whole)],
        ),
    ]);
}

#[test]
fn a_pack_s_files() {
    let deep = "a/b/c/d/e/f/g/h/i.js";
    run(vec![
        row(
            "B1: a dotfile",
            vec![set(&file(".hidden"), "x\n")],
            vec![want("unexpected_file", file(".hidden"), Place::Whole)],
        ),
        row(
            "B1: a file at the root outside the layout",
            vec![set(&file("README.md"), "x\n")],
            vec![want("unexpected_file", file("README.md"), Place::Whole)],
        ),
        row(
            "B1: a .json file other than pack.json",
            vec![set(&file("data/seed.json"), "{}\n")],
            vec![want(
                "unexpected_file",
                file("data/seed.json"),
                Place::Whole,
            )],
        ),
        row(
            "B1: a .mjs file is no module",
            vec![set(&file("util.mjs"), "export const a = 1;\n")],
            vec![want("unexpected_file", file("util.mjs"), Place::Whole)],
        ),
        row(
            "B1: a path too deep",
            vec![set(&file(deep), "export const a = 1;\n")],
            vec![want("unexpected_file", file(deep), Place::Whole)],
        ),
        row(
            "B1: a segment outside the character set",
            vec![set(&file("rules/a b.js"), "export const a = 1;\n")],
            vec![want("unexpected_file", file("rules/a b.js"), Place::Whole)],
        ),
        row(
            "B1: a dot-directory",
            vec![set(&file(".cache/x.js"), "export const a = 1;\n")],
            vec![want("unexpected_file", file(".cache/x.js"), Place::Whole)],
        ),
        row(
            "B2: no pack.json",
            vec![del(&file("pack.json"))],
            vec![want("missing_file", file("pack.json"), Place::Whole)],
        ),
        row(
            "B2: no surface.d.ts",
            vec![del(&file("surface.d.ts"))],
            vec![want("missing_file", file("surface.d.ts"), Place::Whole)],
        ),
        row_under(
            "B3: the surface over its size",
            settings(|s| s.surface_bytes = 10),
            vec![],
            vec![want("too_large", file("surface.d.ts"), Place::Whole)],
        ),
        row(
            "B4: a carriage return",
            vec![set(&file("docs.js"), "// The board.\r\n")],
            vec![want("not_text", file("docs.js"), Place::Line(1))],
        ),
        row(
            "B4: a byte-order mark",
            vec![set(
                &file("lib.js"),
                "\u{feff}export async function cards() {}\n",
            )],
            vec![want("not_text", file("lib.js"), Place::Line(1))],
        ),
        row(
            "B4: not UTF-8",
            vec![bytes(&file("rules/wip.js"), b"// a\n// \xff\n")],
            vec![want("not_text", file("rules/wip.js"), Place::Line(2))],
        ),
        row(
            "B4: a control character",
            vec![set(
                &file("surface.d.ts"),
                "declare const board: {};\n\u{1}\n",
            )],
            vec![want("not_text", file("surface.d.ts"), Place::Line(2))],
        ),
        row(
            "B5: a hidden character",
            vec![set(&file("docs.js"), "// a\n// b\n// c \u{202e}d\n")],
            vec![want("hidden_character", file("docs.js"), Place::Line(3))],
        ),
        row_under(
            "B6: more modules than the environment allows",
            settings(|s| s.modules = 2),
            vec![],
            vec![want("too_many_modules", "packs/board", Place::Whole)],
        ),
        row_under(
            "B6: the modules' bytes together over the limit",
            settings(|s| s.library_bytes = 100),
            vec![],
            vec![want("too_large", "packs/board", Place::Whole)],
        ),
    ]);
}

#[test]
fn pack_json() {
    let m = file("pack.json");
    let pj = |text: &str| vec![set(&m, text)];
    let mrow =
        |what, text: &str, code, at: Place| row(what, pj(text), vec![want(code, m.clone(), at)]);
    run(vec![
        mrow("C1: not JSON", "{", "invalid_json", Place::Line(1)),
        mrow(
            "C1: a key twice",
            "{\"clax_pack\": \"1.0\",\n\"clax_pack\": \"1.0\"}",
            "invalid_json",
            Place::Line(2),
        ),
        mrow("C2: not an object", "[]", "invalid_field", pointer("")),
        mrow("C3: no clax_pack", "{}", "missing_field", pointer("")),
        mrow(
            "C4: three parts",
            r#"{"clax_pack": "1.0.0"}"#,
            "invalid_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C4: a leading zero",
            r#"{"clax_pack": "01.0"}"#,
            "invalid_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C4: a suffix",
            r#"{"clax_pack": "1.0-rc"}"#,
            "invalid_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C4: a number",
            r#"{"clax_pack": 1.0}"#,
            "invalid_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C5: a major not spoken",
            r#"{"clax_pack": "2.0"}"#,
            "unsupported_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C5: a newer minor",
            r#"{"clax_pack": "1.2"}"#,
            "unsupported_version",
            pointer("/clax_pack"),
        ),
        mrow(
            "C6: a member at the top",
            r#"{"clax_pack": "1.0", "name": "board"}"#,
            "unknown_field",
            pointer("/name"),
        ),
        mrow(
            "C6 before C7",
            r#"{"clax_pack": "1.0", "needs": null, "name": "board"}"#,
            "unknown_field",
            pointer("/name"),
        ),
        mrow(
            "C6: in needs",
            r#"{"clax_pack": "1.0", "needs": {"files": []}}"#,
            "unknown_field",
            pointer("/needs/files"),
        ),
        mrow(
            "C6: in needs.db",
            r#"{"clax_pack": "1.0", "needs": {"db": {"delete": []}}}"#,
            "unknown_field",
            pointer("/needs/db/delete"),
        ),
        mrow(
            "C7: needs null",
            r#"{"clax_pack": "1.0", "needs": null}"#,
            "invalid_field",
            pointer("/needs"),
        ),
        mrow(
            "C7: a pattern not a string",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": [1]}}}"#,
            "invalid_field",
            pointer("/needs/db/read/0"),
        ),
        mrow(
            "C7: a pack's name in needs.packs",
            r#"{"clax_pack": "1.0", "needs": {"packs": {"Tasks": []}}}"#,
            "invalid_field",
            pointer("/needs/packs/Tasks"),
        ),
        mrow(
            "C7: an operation's name in needs.packs",
            r#"{"clax_pack": "1.0", "needs": {"packs": {"tasks": ["a-b"]}}}"#,
            "invalid_field",
            pointer("/needs/packs/tasks/0"),
        ),
        mrow(
            "C8: a partial *",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["card*"]}}}"#,
            "invalid_path",
            pointer("/needs/db/read/0"),
        ),
        mrow(
            "C8: a document path",
            r#"{"clax_pack": "1.0", "needs": {"db": {"write": ["cards/c1"]}}}"#,
            "invalid_path",
            pointer("/needs/db/write/0"),
        ),
        mrow(
            "C9: viewers' private documents",
            r#"{"clax_pack": "1.0", "needs": {"db": {"write": ["data/users/*"]}}}"#,
            "private_path",
            pointer("/needs/db/write/0"),
        ),
        mrow(
            "C8 before C9",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["data/users/*"], "write": ["**"]}}}"#,
            "invalid_path",
            pointer("/needs/db/write/0"),
        ),
        mrow(
            "C10: a pattern twice",
            r#"{"clax_pack": "1.0", "needs": {"db": {"read": ["cards", "cards"]}}}"#,
            "duplicate_entry",
            pointer("/needs/db/read/1"),
        ),
        mrow(
            "C10: an operation twice in needs.packs",
            r#"{"clax_pack": "1.0", "needs": {"packs": {"board": ["cards", "cards"]}}}"#,
            "duplicate_entry",
            pointer("/needs/packs/board/1"),
        ),
        mrow(
            "C12: a pack the clax does not list",
            r#"{"clax_pack": "1.0", "needs": {"packs": {"tasks": ["move"]}}}"#,
            "unknown_pack",
            pointer("/needs/packs/tasks"),
        ),
        mrow(
            "C13: a pack that names itself",
            r#"{"clax_pack": "1.0", "needs": {"packs": {"board": ["cards"]}}}"#,
            "dependency_cycle",
            pointer("/needs/packs/board"),
        ),
        row_under(
            "C11: more patterns than the environment allows",
            settings(|s| s.patterns = 1),
            vec![],
            vec![want("too_large", m.clone(), pointer("/needs/db/read"))],
        ),
    ]);
}

#[test]
fn packs_that_depend_on_each_other_in_a_cycle() {
    let mut files = board();
    files.insert(
        "clax.json".into(),
        br#"{"packs": ["board", "tasks"]}"#.to_vec(),
    );
    files.insert(
        file("pack.json"),
        manifest_with(
            "\"needs\": {\n",
            "\"needs\": {\n    \"packs\": {\"tasks\": [\"a\"]},\n",
        )
        .into_bytes(),
    );
    files.insert(
        "packs/tasks/pack.json".into(),
        br#"{"clax_pack": "1.0", "needs": {"packs": {"board": ["cards"]}}}"#.to_vec(),
    );
    files.insert(
        "packs/tasks/surface.d.ts".into(),
        b"declare const tasks: {};\n".to_vec(),
    );
    let r = check(&files, &Settings::default());
    let got: Vec<(&str, &str, &Place, &str)> = r
        .refusals
        .iter()
        .map(|x| (x.code.as_str(), x.file.as_str(), &x.at, x.message.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (
                "dependency_cycle",
                "packs/board/pack.json",
                &pointer("/needs/packs/tasks"),
                "the packs depend on each other in a cycle: board → tasks → board"
            ),
            (
                "dependency_cycle",
                "packs/tasks/pack.json",
                &pointer("/needs/packs/board"),
                "the packs depend on each other in a cycle: tasks → board → tasks"
            ),
        ]
    );
    assert!(r.valid.is_empty());
    assert!(r.packs.iter().all(|p| p.manifest.is_none()));
}

/// A chain of dependencies one longer than one call may pass through
/// ([`crate::MAX_CHAIN`]) is refused on the pack it starts at, and only
/// there: the next pack's chain is within the limit.
#[test]
fn a_chain_of_dependencies_longer_than_one_call_may_pass_through() {
    let names: Vec<String> = (1..=crate::MAX_CHAIN + 1)
        .map(|i| format!("p{i}"))
        .collect();
    let mut files = BTreeMap::new();
    files.insert(
        "clax.json".to_string(),
        serde_json::json!({"packs": names}).to_string().into_bytes(),
    );
    for (i, name) in names.iter().enumerate() {
        let needs = match names.get(i + 1) {
            Some(next) => serde_json::json!({"packs": {next.clone(): ["op"]}}),
            None => serde_json::json!({}),
        };
        files.insert(
            format!("packs/{name}/pack.json"),
            serde_json::json!({"clax_pack": "1.0", "needs": needs})
                .to_string()
                .into_bytes(),
        );
        files.insert(
            format!("packs/{name}/surface.d.ts"),
            format!("declare const {name}: {{}};\n").into_bytes(),
        );
    }
    let r = check(&files, &Settings::default());
    let deep: Vec<(&str, &Place, &str)> = r
        .refusals
        .iter()
        .filter(|x| x.code.as_str() == "dependency_too_deep")
        .map(|x| (x.file.as_str(), &x.at, x.message.as_str()))
        .collect();
    assert_eq!(
        deep,
        [(
            "packs/p1/pack.json",
            &pointer("/needs/packs/p2"),
            "a call of this pack's library can pass through 5 libraries (p1 → p2 → p3 → p4 → p5), and a chain of calls passes through at most 4"
        )]
    );
}

/// A clax of `n` packs, each of which depends on every pack listed after
/// it: the densest graph of dependencies with no cycle.
fn dense_packs(n: usize) -> BTreeMap<String, Vec<u8>> {
    let names: Vec<String> = (1..=n).map(|i| format!("p{i:02}")).collect();
    let mut files = BTreeMap::new();
    files.insert(
        "clax.json".to_string(),
        serde_json::json!({"packs": names}).to_string().into_bytes(),
    );
    for (i, name) in names.iter().enumerate() {
        let packs: serde_json::Map<String, serde_json::Value> = names[i + 1..]
            .iter()
            .map(|next| (next.clone(), serde_json::json!(["op"])))
            .collect();
        files.insert(
            format!("packs/{name}/pack.json"),
            serde_json::json!({"clax_pack": "1.0", "needs": {"packs": packs}})
                .to_string()
                .into_bytes(),
        );
    }
    files
}

/// Packs listed past `Settings::packs` are refused `too_many_packs` and
/// not checked: a clax listing many packs that all depend on each other
/// is checked as quickly as one listing the limit.
#[test]
fn packs_past_the_limit_are_not_checked() {
    let settings = Settings::default();
    let r = check(&dense_packs(40), &settings);
    assert!(
        r.refusals
            .iter()
            .any(|x| x.code.as_str() == "too_many_packs")
    );
    assert_eq!(r.packs.len(), settings.packs);
}

/// The walk for `dependency_too_deep` goes no deeper than the chain the
/// refusal needs, one pack longer than one call may pass through: over
/// many packs that each depend on every later one, it ends at once, and
/// names a chain of that length.
#[test]
fn a_dense_graph_of_dependencies_is_walked_only_as_deep_as_the_limit() {
    let n = 40;
    let r = check(&dense_packs(n), &settings(|s| s.packs = n));
    let first = r
        .refusals
        .iter()
        .find(|x| x.code.as_str() == "dependency_too_deep" && x.file == "packs/p01/pack.json")
        .expect("p01's chain is too deep");
    assert_eq!(
        first.message,
        "a call of this pack's library can pass through 5 libraries (p01 → p02 → p03 → p04 → p05), and a chain of calls passes through at most 4"
    );
}

/// Within a file only the first refusal is said; a report lists the
/// clax's refusals first, then each pack's by step and file.
#[test]
fn what_a_report_says_and_in_what_order() {
    run(vec![
        row(
            "a refused pack.json leaves the modules read",
            vec![
                set(&file("pack.json"), "{}"),
                set(&file("docs.js"), "export default 1;\n"),
            ],
            vec![
                want("missing_field", file("pack.json"), pointer("")),
                want("library_module", file("docs.js"), Place::Line(1)),
            ],
        ),
        row(
            "the clax first, then the pack's by step",
            vec![
                set("packs/extra/x.md", "x\n"),
                set(&file("rules/wip.js"), "export var n = 1;\n"),
                set(&file("README.md"), "x\n"),
            ],
            vec![
                want("unlisted_pack", "packs/extra", Place::Whole),
                want("unexpected_file", file("README.md"), Place::Whole),
                want("library_module", file("rules/wip.js"), Place::Line(1)),
            ],
        ),
    ]);

    let mut files: BTreeMap<String, Vec<u8>> = board();
    for name in ["a", "b", "c", "d"] {
        files.insert(file(&format!("{name}.md")), b"x\n".to_vec());
    }
    let r = check(&files, &settings(|s| s.refusals = 2));
    assert_eq!(r.refusals.len(), 2);
    assert_eq!(r.unread, 2);
    assert_eq!(r.refusals[0].file, file("a.md"));
    assert!(!r.ok());
    assert!(
        r.refusals[0]
            .to_string()
            .starts_with("packs/board/a.md: unexpected_file: "),
        "{}",
        r.refusals[0]
    );
    let text = replaced(&file("pack.json"), "\"needs\"", "\"wants\"");
    let r = report(&[(&file("pack.json"), Some(text.as_str()))]);
    assert_eq!(
        r.refusals[0].to_string(),
        "packs/board/pack.json: /wants: unknown_field: `wants` is not a member of `pack.json` in Pack API 1.0, which has `clax_pack`, `needs`"
    );
}
