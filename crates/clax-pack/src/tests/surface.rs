//! Each refusal of section 9 that needs the surface (rows `C14`, `C15`,
//! `D`) or `lib.js` against it (`E1`, `E2`, `E9`, `E10`): the example clax
//! with one small change, and exactly what is refused, with its code,
//! file and place.

use super::example::TASKS_SURFACE;
use super::refusals::{Edit, P, del, file, row, run, set, want};
use super::{board, check, manifest_with, pointer, replaced};
use crate::{Place, Settings};

/// The example clax with its pack named `to`: every file moved to
/// `packs/<to>/`, and `clax.json` listing it.
fn renamed(to: &str) -> Vec<Edit> {
    let mut edits = vec![set(
        "clax.json",
        &format!(r#"{{"capabilities": {{"db": {{}}}}, "packs": ["{to}"]}}"#),
    )];
    for (path, bytes) in board() {
        if let Some(rel) = path.strip_prefix(P) {
            edits.push(del(&path));
            edits.push((format!("packs/{to}/{rel}"), Some(bytes)));
        }
    }
    edits
}

/// The example clax beside a pack `tasks` of one operation, `tasks.move`,
/// with `tasks`'s `pack.json` `tasks_manifest` and the board's
/// `needs.packs` `needs`.
pub(super) fn with_tasks(tasks_manifest: &str, needs: &str) -> Vec<Edit> {
    vec![
        set(
            "clax.json",
            r#"{"capabilities": {"db": {}}, "packs": ["board", "tasks"]}"#,
        ),
        set("packs/tasks/pack.json", tasks_manifest),
        set("packs/tasks/surface.d.ts", TASKS_SURFACE),
        set(
            "packs/tasks/lib.js",
            "export async function move(id) {\n  return id;\n}\n",
        ),
        set(
            &file("pack.json"),
            &manifest_with(
                "\"needs\": {\n",
                &format!("\"needs\": {{\n    \"packs\": {needs},\n"),
            ),
        ),
    ]
}

#[test]
fn needs_against_the_clax() {
    run(vec![
        row(
            "C14: an operation the other pack does not have",
            with_tasks(r#"{"clax_pack": "1.0"}"#, r#"{"tasks": ["remove"]}"#),
            vec![want(
                "unknown_operation",
                file("pack.json"),
                pointer("/needs/packs/tasks/0"),
            )],
        ),
        row(
            "C15: documents, and no db capability",
            vec![set("clax.json", r#"{"packs": ["board"]}"#)],
            vec![want(
                "missing_capability",
                file("pack.json"),
                pointer("/needs/db"),
            )],
        ),
        row(
            "C15: a capabilities object without db",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"artifact": {}}, "packs": ["board"]}"#,
            )],
            vec![want(
                "missing_capability",
                file("pack.json"),
                pointer("/needs/db"),
            )],
        ),
        row(
            "C16: a pack that depends on a refused pack",
            [
                with_tasks(r#"{"clax_pack": "1.0"}"#, r#"{"tasks": ["move"]}"#),
                vec![set("packs/tasks/lib.js", "export async function move( {\n")],
            ]
            .concat(),
            vec![
                want(
                    "dependency_refused",
                    file("pack.json"),
                    pointer("/needs/packs/tasks"),
                ),
                want("library_syntax", "packs/tasks/lib.js", Place::Line(2)),
            ],
        ),
    ]);
}

#[test]
fn the_surface() {
    let mut rows = Vec::new();
    // Clax's own, a prompt file's prefix, a TypeScript reserved word, a
    // reserved word in strict mode, a field of a step.
    for name in ["clax", "runs", "core", "class", "static", "title"] {
        rows.push(row(
            "D1: a reserved name",
            renamed(name),
            vec![want(
                "reserved_name",
                format!("packs/{name}/surface.d.ts"),
                Place::Whole,
            )],
        ));
    }
    let surface = file("surface.d.ts");
    let edit = |from: &str, to: &str| vec![set(&surface, &replaced(&surface, from, to))];
    rows.push(row(
        "D2: not a host's surface",
        edit("cards(): Promise", "cards(: Promise"),
        vec![want("invalid_definition", surface.clone(), Place::Line(4))],
    ));
    rows.push(row(
        "D2: a surface that charges",
        edit("not archived. @read", "not archived. @spend"),
        vec![want("invalid_definition", surface.clone(), Place::Line(4))],
    ));
    rows.push(row(
        "D2: an operation that waits",
        edit("not archived. @read", "not archived. @read @waits"),
        vec![want("invalid_definition", surface.clone(), Place::Line(3))],
    ));
    rows.push(row(
        "D2: request kinds",
        vec![set(
            &surface,
            &format!(
                "{}interface Kinds {{\n  /** A task. @allow board.* */\n  task(request: {{ ask: string }}): {{ done: boolean }};\n}}\n",
                String::from_utf8(board()[&surface].clone()).unwrap()
            ),
        )],
        vec![want("invalid_definition", surface.clone(), Place::Line(23))],
    ));
    rows.push(row(
        "D3: a surface named apart from its directory",
        edit("declare const board:", "declare const boards:"),
        vec![want("name_mismatch", surface.clone(), Place::Whole)],
    ));
    rows.push(row(
        "D4: a result that holds Content",
        edit("cards(): Promise<Card[]>", "cards(): Promise<Content>"),
        vec![want("library_content", surface.clone(), Place::Whole)],
    ));
    run(rows);
}

#[test]
fn lib_js_against_the_surface() {
    let lib = file("lib.js");
    let lib_text = String::from_utf8(board()[&lib].clone()).unwrap();
    run(vec![
        row(
            "E1: operations and no lib.js",
            vec![del(&lib), del(&file("docs.js")), del(&file("rules/wip.js"))],
            vec![want("missing_file", lib.clone(), Place::Whole)],
        ),
        row(
            "E2: a lib.js and no operation",
            vec![set(
                &file("surface.d.ts"),
                "/** Nothing. */\ndeclare const board: {};\n",
            )],
            vec![want("unexpected_file", lib.clone(), Place::Whole)],
        ),
        row(
            "E9: an operation lib.js does not export",
            vec![set(
                &lib,
                &lib_text.replace("export { listColumns as \"columns.list\" };\n", ""),
            )],
            vec![want("missing_export", lib.clone(), Place::Whole)],
        ),
        row(
            "E10: an export that names no operation",
            vec![set(
                &lib,
                &format!("{lib_text}export async function archive() {{}}\n"),
            )],
            vec![want("unexpected_export", lib.clone(), Place::Line(57))],
        ),
        row(
            "E4: lib.js exports what is no async function",
            vec![set(&lib, &format!("{lib_text}export const n = 1;\n"))],
            vec![want("library_module", lib.clone(), Place::Line(57))],
        ),
        row(
            "E4: lib.js exports an imported function",
            vec![set(
                &lib,
                &lib_text.replace(
                    "export { listColumns as \"columns.list\" };",
                    "export { listColumns as \"columns.list\", live };",
                ),
            )],
            vec![want("library_module", lib.clone(), Place::Line(56))],
        ),
    ]);
}

/// A pack refused anywhere has no hash, and is not valid; a valid pack
/// carries its library.
#[test]
fn only_a_valid_pack_has_a_hash() {
    let files = board();
    let r = check(&files, &Settings::default());
    let [v] = r.valid.as_slice() else {
        panic!("one valid pack: {:?}", r.refusals)
    };
    assert_eq!(v.surface.name(), "board");
    let rules = clax_core::db::Rules::default();
    assert!(v.may_read("cards", &rules) && v.may_write("columns", &rules));
    assert!(!v.may_read("boards", &rules) && !v.may_read("cards/c1/notes", &rules));

    let mut broken = files.clone();
    broken.insert(
        file("surface.d.ts"),
        replaced(
            &file("surface.d.ts"),
            "declare const board:",
            "declare const boards:",
        )
        .into_bytes(),
    );
    let r = check(&broken, &Settings::default());
    assert!(r.valid.is_empty() && !r.ok());
    assert!(r.packs[0].surface.is_none());
}
