//! Each refusal of section 11 that needs no surface, rule by rule: the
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
            "A1: bot is not an object",
            vec![set("clax.json", r#"{"bot": 1}"#)],
            vec![want("invalid_field", "clax.json", pointer("/bot"))],
        ),
        row(
            "A1: bot.packs is not an array",
            vec![set("clax.json", r#"{"bot": {"packs": "board"}}"#)],
            vec![want("invalid_field", "clax.json", pointer("/bot/packs"))],
        ),
        row(
            "A1: a name is not a string",
            vec![set("clax.json", r#"{"bot": {"packs": [1]}}"#)],
            vec![want("invalid_field", "clax.json", pointer("/bot/packs/0"))],
        ),
        row(
            "A2: a pack listed twice",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "board"]}}"#,
            )],
            vec![want(
                "duplicate_entry",
                "clax.json",
                pointer("/bot/packs/1"),
            )],
        ),
        row(
            "A3: a name that breaks the grammar",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "Board2"]}}"#,
            )],
            vec![want("invalid_name", "clax.json", pointer("/bot/packs/1"))],
        ),
        row(
            "A4: a pack with no directory",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "tasks"]}}"#,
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
            vec![want("too_many_packs", "clax.json", pointer("/bot/packs"))],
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
    let deep = "skills/a/b/c/d/e/f/g/h.md";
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
            "B1: a directory outside the layout",
            vec![set(&file("docs/a.md"), "x\n")],
            vec![want("unexpected_file", file("docs/a.md"), Place::Whole)],
        ),
        row(
            "B1: a .json file below an entry directory",
            vec![set(&file("skills/sub/x.json"), "{}\n")],
            vec![want(
                "unexpected_file",
                file("skills/sub/x.json"),
                Place::Whole,
            )],
        ),
        row(
            "B1: a path too deep",
            vec![set(&file(deep), "x\n")],
            vec![want("unexpected_file", file(deep), Place::Whole)],
        ),
        row(
            "B1: a file that is neither an entry nor text",
            vec![set(&file("skills/x.png"), "x\n")],
            vec![want("unexpected_file", file("skills/x.png"), Place::Whole)],
        ),
        row(
            "B1: a segment outside the character set",
            vec![set(&file("skills/a b.md"), "x\n")],
            vec![want("unexpected_file", file("skills/a b.md"), Place::Whole)],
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
        row(
            "B3: a skill's name",
            vec![set(&file("skills/Wip.json"), "{}\n")],
            vec![want("invalid_name", file("skills/Wip.json"), Place::Whole)],
        ),
        row(
            "B3: an agent's name",
            vec![set(&file("agents/groomer-.json"), "{}\n")],
            vec![want(
                "invalid_name",
                file("agents/groomer-.json"),
                Place::Whole,
            )],
        ),
        row(
            "B3: a case's name",
            vec![set(&file("cases/move_it.json"), "{}\n")],
            vec![want(
                "invalid_name",
                file("cases/move_it.json"),
                Place::Whole,
            )],
        ),
        row_under(
            "B4: a skill's text file over the skill text's size",
            settings(|s| s.text_bytes = 10),
            vec![],
            vec![want(
                "too_large",
                file("skills/wip-limits.md"),
                Place::Whole,
            )],
        ),
        row(
            "B5: a carriage return",
            vec![set(&file("agents/groomer.txt"), "You groom.\r\n")],
            vec![want("not_text", file("agents/groomer.txt"), Place::Line(1))],
        ),
        row(
            "B5: a byte-order mark",
            vec![set(
                &file("lib.js"),
                "\u{feff}export async function cards() {}\n",
            )],
            vec![want("not_text", file("lib.js"), Place::Line(1))],
        ),
        row(
            "B5: not UTF-8",
            vec![bytes(
                &file("cases/move-archived.json"),
                b"{\n\"test\": \"\xff\"}\n",
            )],
            vec![want(
                "not_text",
                file("cases/move-archived.json"),
                Place::Line(2),
            )],
        ),
        row(
            "B5: a control character",
            vec![set(
                &file("surface.d.ts"),
                "declare const board: {};\n\u{1}\n",
            )],
            vec![want("not_text", file("surface.d.ts"), Place::Line(2))],
        ),
        row(
            "B6: a hidden character",
            vec![set(&file("skills/wip-limits.md"), "a\nb\nc \u{202e}d\n")],
            vec![want(
                "hidden_character",
                file("skills/wip-limits.md"),
                Place::Line(3),
            )],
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
            r#"{"clax_pack": "1.0", "data": -1, "name": "board"}"#,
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
            "C7: data below 0",
            r#"{"clax_pack": "1.0", "data": -1}"#,
            "invalid_field",
            pointer("/data"),
        ),
        mrow(
            "C7: data above its range",
            r#"{"clax_pack": "1.0", "data": 2147483648}"#,
            "invalid_field",
            pointer("/data"),
        ),
        mrow(
            "C7: data with a fraction",
            r#"{"clax_pack": "1.0", "data": 1.5}"#,
            "invalid_field",
            pointer("/data"),
        ),
        mrow(
            "C7: data null",
            r#"{"clax_pack": "1.0", "data": null}"#,
            "invalid_field",
            pointer("/data"),
        ),
        mrow(
            "C7: needs null",
            r#"{"clax_pack": "1.0", "needs": null}"#,
            "invalid_field",
            pointer("/needs"),
        ),
        mrow(
            "C7: page not an array",
            r#"{"clax_pack": "1.0", "page": "selection"}"#,
            "invalid_field",
            pointer("/page"),
        ),
        mrow(
            "C7: page names no operation",
            r#"{"clax_pack": "1.0", "page": ["a b"]}"#,
            "invalid_field",
            pointer("/page/0"),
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
            "C10: a page entry twice",
            r#"{"clax_pack": "1.0", "page": ["selection", "selection"]}"#,
            "duplicate_entry",
            pointer("/page/1"),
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
        br#"{"bot": {"packs": ["board", "tasks"]}}"#.to_vec(),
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

/// A chain of dependencies one longer than a run places
/// ([`crate::PLACE_LEVELS`]) is refused on the pack it starts at, and
/// only there: the next pack's chain is within the limit.
#[test]
fn a_chain_of_dependencies_longer_than_a_run_places() {
    let names: Vec<String> = (1..=crate::PLACE_LEVELS + 1)
        .map(|i| format!("p{i}"))
        .collect();
    let mut files = BTreeMap::new();
    files.insert(
        "clax.json".to_string(),
        serde_json::json!({"bot": {"packs": names}})
            .to_string()
            .into_bytes(),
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
        serde_json::json!({"bot": {"packs": names}})
            .to_string()
            .into_bytes(),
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
/// refusal needs, one pack longer than a run places: over many packs that
/// each depend on every later one, it ends at once, and names a chain of
/// that length.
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

/// `data` written as a whole number with a fraction of zero is that
/// number, as JSON Schema's `integer` is.
#[test]
fn a_whole_number_may_be_written_with_a_zero_fraction() {
    let text = manifest_with("\"data\": 1", "\"data\": 2.0");
    let r = report(&[(&file("pack.json"), Some(text.as_str()))]);
    assert_eq!(r.refusals, vec![]);
    assert_eq!(r.packs[0].manifest.as_ref().unwrap().data, 2);
}

const SKILL: &str = "skills/extra.json";

fn skill(text: &str) -> Vec<Edit> {
    vec![set(&file(SKILL), text)]
}

#[test]
fn a_skill() {
    let s = file(SKILL);
    let srow =
        |what, text: &str, code, at: Place| row(what, skill(text), vec![want(code, s.clone(), at)]);
    let ok = r#""description": "D.", "about": ["board.move"]"#;
    run(vec![
        srow("F1: not JSON", "{", "invalid_json", Place::Line(1)),
        srow(
            "F2: a member 4.1 does not name",
            &format!(r#"{{{ok}, "text": "T", "title": "x"}}"#),
            "unknown_field",
            pointer("/title"),
        ),
        srow(
            "F2: a member of the reference",
            &format!(r#"{{{ok}, "text": {{"file": "wip-limits.md", "x": 1}}}}"#),
            "unknown_field",
            pointer("/text/x"),
        ),
        srow(
            "F2 before F3",
            r#"{"title": 1}"#,
            "unknown_field",
            pointer("/title"),
        ),
        srow(
            "F3: no about",
            r#"{"description": "D.", "text": "T"}"#,
            "missing_field",
            pointer(""),
        ),
        srow(
            "F3: a reference with no file",
            &format!(r#"{{{ok}, "text": {{}}}}"#),
            "missing_field",
            pointer("/text"),
        ),
        srow("F4: not an object", "[]", "invalid_field", pointer("")),
        srow(
            "F4: a description of two lines",
            r#"{"description": "a\nb", "about": ["board.move"], "text": "T"}"#,
            "invalid_field",
            pointer("/description"),
        ),
        srow(
            "F4: a description with white space at an end",
            r#"{"description": " D.", "about": ["board.move"], "text": "T"}"#,
            "invalid_field",
            pointer("/description"),
        ),
        srow(
            "F4: a description null",
            r#"{"description": null, "about": ["board.move"], "text": "T"}"#,
            "invalid_field",
            pointer("/description"),
        ),
        srow(
            "F4: an empty about",
            r#"{"description": "D.", "about": [], "text": "T"}"#,
            "invalid_field",
            pointer("/about"),
        ),
        srow(
            "F4: an about entry not a string",
            r#"{"description": "D.", "about": [1], "text": "T"}"#,
            "invalid_field",
            pointer("/about/0"),
        ),
        srow(
            "F4: text a number",
            &format!(r#"{{{ok}, "text": 5}}"#),
            "invalid_field",
            pointer("/text"),
        ),
        srow(
            "F4: text empty",
            &format!(r#"{{{ok}, "text": ""}}"#),
            "invalid_field",
            pointer("/text"),
        ),
        srow(
            "F4: a file reference not a string",
            &format!(r#"{{{ok}, "text": {{"file": 1}}}}"#),
            "invalid_field",
            pointer("/text/file"),
        ),
        srow(
            "F4: a control character in the text",
            &format!(r#"{{{ok}, "text": "a\u0001"}}"#),
            "invalid_field",
            pointer("/text"),
        ),
        srow(
            "F4: a hidden character in the text",
            &format!(r#"{{{ok}, "text": "a\u202eb"}}"#),
            "hidden_character",
            pointer("/text"),
        ),
        srow(
            "F4: a hidden character in the description",
            r#"{"description": "D\u200b.", "about": ["board.move"], "text": "T"}"#,
            "hidden_character",
            pointer("/description"),
        ),
        srow(
            "F5: an about entry that is no pattern",
            r#"{"description": "D.", "about": ["clax.files"], "text": "T"}"#,
            "invalid_pattern",
            pointer("/about/0"),
        ),
        srow(
            "F6: an about entry twice",
            r#"{"description": "D.", "about": ["board.*", "board.*"], "text": "T"}"#,
            "duplicate_entry",
            pointer("/about/1"),
        ),
        srow(
            "F8: a reference out of the directory",
            &format!(r#"{{{ok}, "text": {{"file": "../wip-limits.md"}}}}"#),
            "invalid_reference",
            pointer("/text/file"),
        ),
        srow(
            "F8: a reference from the root",
            &format!(r#"{{{ok}, "text": {{"file": "/wip-limits.md"}}}}"#),
            "invalid_reference",
            pointer("/text/file"),
        ),
        srow(
            "F8: a reference to a file that is not text",
            &format!(r#"{{{ok}, "text": {{"file": "wip-limits.json"}}}}"#),
            "invalid_reference",
            pointer("/text/file"),
        ),
        srow(
            "F9: a reference to no file",
            &format!(r#"{{{ok}, "text": {{"file": "nope.md"}}}}"#),
            "missing_reference",
            pointer("/text/file"),
        ),
        row(
            "F9: a reference to an empty file",
            vec![
                set(&s, &format!(r#"{{{ok}, "text": {{"file": "empty.md"}}}}"#)),
                set(&file("skills/empty.md"), ""),
            ],
            vec![want("invalid_field", s.clone(), pointer("/text/file"))],
        ),
        srow(
            "F10: a description over its size",
            &format!(
                r#"{{"description": "{}", "about": ["board.move"], "text": "T"}}"#,
                "d".repeat(clax_surface::Limits::default().doc_bytes + 1)
            ),
            "too_large",
            pointer("/description"),
        ),
        row_under(
            "F10: inline text over its size",
            settings(|s| s.text_bytes = 400),
            skill(&format!(r#"{{{ok}, "text": "{}"}}"#, "t".repeat(401))),
            vec![
                want("too_large", file("skills/wip-limits.md"), Place::Whole),
                want("too_large", s.clone(), pointer("/text")),
            ],
        ),
        row_under(
            "F11: more skills than the environment allows",
            settings(|s| s.skills = 0),
            vec![],
            vec![want("too_many_skills", file("skills"), Place::Whole)],
        ),
        row(
            "a skill of a subdirectory's file",
            vec![
                set(
                    &s,
                    &format!(r#"{{{ok}, "text": {{"file": "texts/extra.md"}}}}"#),
                ),
                set(&file("skills/texts/extra.md"), "More.\n"),
            ],
            vec![],
        ),
    ]);
}

const AGENT: &str = "agents/extra.json";

#[test]
fn an_agent() {
    let a = file(AGENT);
    let arow = |what, text: &str, code, at: Place| {
        row(what, vec![set(&a, text)], vec![want(code, a.clone(), at)])
    };
    let ok = r#""kind": "task", "allow": []"#;
    run(vec![
        arow("G1: not JSON", "{", "invalid_json", Place::Line(1)),
        arow(
            "G2: a member 5.1 does not name",
            &format!(r#"{{{ok}, "words": "W", "name": "x"}}"#),
            "unknown_field",
            pointer("/name"),
        ),
        arow(
            "G2: a member of limits",
            &format!(r#"{{{ok}, "words": "W", "limits": {{"max_tokens": 5}}}}"#),
            "unknown_field",
            pointer("/limits/max_tokens"),
        ),
        arow(
            "G2: a member of the reference",
            &format!(r#"{{{ok}, "words": {{"file": "groomer.txt", "x": 1}}}}"#),
            "unknown_field",
            pointer("/words/x"),
        ),
        arow(
            "G3: no kind",
            r#"{"allow": [], "words": "W"}"#,
            "missing_field",
            pointer(""),
        ),
        arow(
            "G3: a reference with no file",
            &format!(r#"{{{ok}, "words": {{}}}}"#),
            "missing_field",
            pointer("/words"),
        ),
        arow("G4: not an object", "5", "invalid_field", pointer("")),
        arow(
            "G4: a kind that is no name",
            r#"{"kind": "1x", "allow": [], "words": "W"}"#,
            "invalid_field",
            pointer("/kind"),
        ),
        arow(
            "G4: a kind not a string",
            r#"{"kind": 1, "allow": [], "words": "W"}"#,
            "invalid_field",
            pointer("/kind"),
        ),
        arow(
            "G4: allow not an array",
            r#"{"kind": "task", "allow": "board.*", "words": "W"}"#,
            "invalid_field",
            pointer("/allow"),
        ),
        arow(
            "G4: a model that is no tier",
            &format!(r#"{{{ok}, "words": "W", "model": "Quick"}}"#),
            "invalid_field",
            pointer("/model"),
        ),
        arow(
            "G4: a start that is no level",
            &format!(r#"{{{ok}, "words": "W", "start": "members"}}"#),
            "invalid_field",
            pointer("/start"),
        ),
        arow(
            "G4: a start not a string",
            &format!(r#"{{{ok}, "words": "W", "start": 2}}"#),
            "invalid_field",
            pointer("/start"),
        ),
        arow(
            "G4: a model null",
            &format!(r#"{{{ok}, "words": "W", "model": null}}"#),
            "invalid_field",
            pointer("/model"),
        ),
        arow(
            "G4: limits not an object",
            &format!(r#"{{{ok}, "words": "W", "limits": []}}"#),
            "invalid_field",
            pointer("/limits"),
        ),
        arow(
            "G4: a limit out of range",
            &format!(r#"{{{ok}, "words": "W", "limits": {{"max_run_minutes": 0}}}}"#),
            "invalid_field",
            pointer("/limits/max_run_minutes"),
        ),
        arow(
            "G4: words a number",
            &format!(r#"{{{ok}, "words": 5}}"#),
            "invalid_field",
            pointer("/words"),
        ),
        arow(
            "G4: a hidden character in the words",
            &format!(r#"{{{ok}, "words": "W\u2066"}}"#),
            "hidden_character",
            pointer("/words"),
        ),
        arow(
            "G6: an allow entry that is no pattern",
            r#"{"kind": "task", "allow": ["board.then"], "words": "W"}"#,
            "invalid_pattern",
            pointer("/allow/0"),
        ),
        arow(
            "G7: an allow entry twice",
            r#"{"kind": "task", "allow": ["board.move", "board.move"], "words": "W"}"#,
            "duplicate_entry",
            pointer("/allow/1"),
        ),
        arow(
            "G9: a reference through ..",
            &format!(r#"{{{ok}, "words": {{"file": "a/../groomer.txt"}}}}"#),
            "invalid_reference",
            pointer("/words/file"),
        ),
        arow(
            "G10: a reference to no file",
            &format!(r#"{{{ok}, "words": {{"file": "nope.txt"}}}}"#),
            "missing_reference",
            pointer("/words/file"),
        ),
        row_under(
            "G11: words over their size",
            settings(|s| s.words_bytes = 300),
            vec![set(
                &a,
                &format!(r#"{{{ok}, "words": "{}"}}"#, "w".repeat(301)),
            )],
            vec![want("too_large", a.clone(), pointer("/words"))],
        ),
        row_under(
            "G12: more agents than the environment allows",
            settings(|s| s.agents = 0),
            vec![],
            vec![want("too_many_agents", file("agents"), Place::Whole)],
        ),
    ]);
}

const CASE: &str = "cases/extra.json";

#[test]
fn a_case() {
    let c = file(CASE);
    let crow = |what, text: &str, code, at: Place| {
        row(what, vec![set(&c, text)], vec![want(code, c.clone(), at)])
    };
    let t = r#""test": "board.move""#;
    run(vec![
        crow("H1: not JSON", "{", "invalid_json", Place::Line(1)),
        crow(
            "H2: an eval",
            &format!(r#"{{{t}, "eval": true, "expect": {{"result": 1}}}}"#),
            "reserved_field",
            pointer("/eval"),
        ),
        crow(
            "H2 before H3",
            &format!(r#"{{{t}, "note": 1, "fixture": "f", "expect": {{"result": 1}}}}"#),
            "reserved_field",
            pointer("/fixture"),
        ),
        crow(
            "H2: calls in expect",
            &format!(r#"{{{t}, "expect": {{"result": 1, "calls": []}}}}"#),
            "reserved_field",
            pointer("/expect/calls"),
        ),
        crow(
            "H2: assertions as expect.documents",
            &format!(r#"{{{t}, "expect": {{"result": 1, "documents": []}}}}"#),
            "reserved_field",
            pointer("/expect/documents"),
        ),
        crow(
            "H3: a member 7.1 does not name",
            &format!(r#"{{{t}, "note": 1, "expect": {{"result": 1}}}}"#),
            "unknown_field",
            pointer("/note"),
        ),
        crow(
            "H3: a member of expect",
            &format!(r#"{{{t}, "expect": {{"result": 1, "value": 1}}}}"#),
            "unknown_field",
            pointer("/expect/value"),
        ),
        crow(
            "H4: no test",
            r#"{"expect": {"result": 1}}"#,
            "missing_field",
            pointer(""),
        ),
        crow(
            "H4: neither result nor error",
            &format!(r#"{{{t}, "expect": {{}}}}"#),
            "missing_field",
            pointer("/expect"),
        ),
        crow("H5: not an object", "[]", "invalid_field", pointer("")),
        crow(
            "H5: test null",
            r#"{"test": null, "expect": {"result": 1}}"#,
            "invalid_field",
            pointer("/test"),
        ),
        crow(
            "H5: a test with no operation",
            r#"{"test": "board", "expect": {"result": 1}}"#,
            "invalid_field",
            pointer("/test"),
        ),
        crow(
            "H5: a test of no pack's name",
            r#"{"test": "Board.move", "expect": {"result": 1}}"#,
            "invalid_field",
            pointer("/test"),
        ),
        crow(
            "H5: expect not an object",
            &format!(r#"{{{t}, "expect": 5}}"#),
            "invalid_field",
            pointer("/expect"),
        ),
        crow(
            "H5: both result and error",
            &format!(r#"{{{t}, "expect": {{"result": 1, "error": "not_found"}}}}"#),
            "invalid_field",
            pointer("/expect"),
        ),
        crow(
            "H5: args not an array",
            &format!(r#"{{{t}, "args": {{}}, "expect": {{"result": 1}}}}"#),
            "invalid_field",
            pointer("/args"),
        ),
        crow(
            "H5: an error that is no code",
            &format!(r#"{{{t}, "expect": {{"error": "Not"}}}}"#),
            "invalid_field",
            pointer("/expect/error"),
        ),
        crow(
            "H5: documents not an object",
            &format!(r#"{{{t}, "documents": [], "expect": {{"result": 1}}}}"#),
            "invalid_field",
            pointer("/documents"),
        ),
        crow(
            "H5: a collection not an object",
            &format!(r#"{{{t}, "documents": {{"cards": []}}, "expect": {{"result": 1}}}}"#),
            "invalid_field",
            pointer("/documents/cards"),
        ),
        crow(
            "H5: expect.documents another string",
            &format!(r#"{{{t}, "expect": {{"result": 1, "documents": "same"}}}}"#),
            "invalid_field",
            pointer("/expect/documents"),
        ),
        crow(
            "H8: a seeded document path",
            &format!(r#"{{{t}, "documents": {{"cards/c1": {{}}}}, "expect": {{"result": 1}}}}"#),
            "invalid_path",
            pointer("/documents/cards~1c1"),
        ),
        crow(
            "H8: a document ID",
            &format!(
                r#"{{{t}, "documents": {{"cards": {{"..": {{}}}}}}, "expect": {{"result": 1}}}}"#
            ),
            "invalid_path",
            pointer("/documents/cards/.."),
        ),
        crow(
            "H8: an expected collection path",
            &format!(r#"{{{t}, "expect": {{"result": 1, "documents": {{"a/b": {{}}}}}}}}"#),
            "invalid_path",
            pointer("/expect/documents/a~1b"),
        ),
        crow(
            "H9: a body that is not an object",
            &format!(
                r#"{{{t}, "documents": {{"cards": {{"c1": 5}}}}, "expect": {{"result": 1}}}}"#
            ),
            "invalid_document",
            pointer("/documents/cards/c1"),
        ),
        row(
            "an argument of null, left out, and an empty store",
            vec![set(
                &c,
                r#"{"test": "board.cards", "args": [null], "documents": {}, "expect": {"result": []}}"#,
            )],
            vec![],
        ),
    ]);
}

#[test]
fn the_whole_pack() {
    run(vec![
        row(
            "I1: an agent's text file nothing names",
            vec![set(&file("agents/unused.txt"), "x\n")],
            vec![want(
                "unexpected_file",
                file("agents/unused.txt"),
                Place::Whole,
            )],
        ),
        row(
            "I1: a skill's text file nothing names",
            vec![set(&file("skills/notes/extra.md"), "x\n")],
            vec![want(
                "unexpected_file",
                file("skills/notes/extra.md"),
                Place::Whole,
            )],
        ),
        row(
            "I1: a text file under cases/",
            vec![set(&file("cases/notes.md"), "x\n")],
            vec![want(
                "unexpected_file",
                file("cases/notes.md"),
                Place::Whole,
            )],
        ),
    ]);
}

/// Within a file only the first refusal is said; a pack whose
/// `pack.json` or surface is refused has none of its entries checked;
/// a report lists the clax's refusals first, then each pack's by step.
#[test]
fn what_a_report_says_and_in_what_order() {
    let bad_skill = (file(SKILL), Some(b"{\"title\": 1}".to_vec()));
    let bad_agent = (file(AGENT), Some(b"{".to_vec()));
    run(vec![
        row(
            "a refused pack.json hides the entries",
            vec![set(&file("pack.json"), "{}"), bad_skill.clone()],
            vec![want("missing_field", file("pack.json"), pointer(""))],
        ),
        row(
            "a missing surface hides the entries",
            vec![del(&file("surface.d.ts")), bad_agent.clone()],
            vec![want("missing_file", file("surface.d.ts"), Place::Whole)],
        ),
        row(
            "the clax first, then the pack's by step",
            vec![
                set("packs/extra/x.md", "x\n"),
                bad_agent.clone(),
                bad_skill.clone(),
                set(&file("README.md"), "x\n"),
            ],
            vec![
                want("unlisted_pack", "packs/extra", Place::Whole),
                want("unexpected_file", file("README.md"), Place::Whole),
                want("unknown_field", file(SKILL), pointer("/title")),
                want("invalid_json", file(AGENT), Place::Line(1)),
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
    let text = replaced(&file("pack.json"), "\"page\"", "\"pages\"");
    let r = report(&[(&file("pack.json"), Some(text.as_str()))]);
    assert_eq!(
        r.refusals[0].to_string(),
        "packs/board/pack.json: /pages: unknown_field: `pages` is not a member of `pack.json` in Pack API 1.0, which has `clax_pack`, `needs`, `data`, `page`"
    );
}
