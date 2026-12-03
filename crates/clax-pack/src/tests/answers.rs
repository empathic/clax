//! Each refusal of section 11 that needs the surface or the library,
//! rule by rule, and each refusal of section 8.3: the example clax with
//! one small change, and exactly what is refused, with its code, file
//! and place.

use super::example::TASKS_SURFACE;
use super::refusals::{Edit, P, del, file, row, run, set, want};
use super::{board, check, manifest_with, pointer, replaced};
use crate::{Place, Settings};

const LIB: &str = "lib.js";

/// The example's `lib.js` with `line` added at its end, and the line it
/// is.
fn lib_with(line: &str) -> (Vec<Edit>, Place) {
    let text = String::from_utf8(board()[&file(LIB)].clone()).unwrap();
    let at = text.lines().count() + 1;
    (
        vec![set(&file(LIB), &format!("{text}{line}\n"))],
        Place::Line(at),
    )
}

/// The example clax with its pack named `to`: every file moved to
/// `packs/<to>/`, and `clax.json` listing it.
fn renamed(to: &str) -> Vec<Edit> {
    let mut edits = vec![set(
        "clax.json",
        &format!(r#"{{"capabilities": {{"db": {{}}}}, "bot": {{"packs": ["{to}"]}}}}"#),
    )];
    for (path, bytes) in board() {
        if let Some(rel) = path.strip_prefix(P) {
            edits.push(del(&path));
            edits.push((format!("packs/{to}/{rel}"), Some(bytes)));
        }
    }
    edits
}

/// The example clax beside a pack `tasks` of one library operation,
/// `tasks.move`, with `tasks`'s `pack.json` `tasks_manifest` and the
/// board's `needs.packs` `needs`.
fn with_tasks(tasks_manifest: &str, needs: &str) -> Vec<Edit> {
    vec![
        set(
            "clax.json",
            r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "tasks"]}}"#,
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
            "C15: an operation the other pack's page answers",
            [
                with_tasks(
                    r#"{"clax_pack": "1.0", "page": ["move"]}"#,
                    r#"{"tasks": ["move"]}"#,
                ),
                vec![del("packs/tasks/lib.js")],
            ]
            .concat(),
            vec![want(
                "not_library_operation",
                file("pack.json"),
                pointer("/needs/packs/tasks/0"),
            )],
        ),
        row(
            "C16: documents, and no db capability",
            vec![set("clax.json", r#"{"bot": {"packs": ["board"]}}"#)],
            vec![want(
                "missing_capability",
                file("pack.json"),
                pointer("/needs/db"),
            )],
        ),
        row(
            "C16: a capabilities object without db",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"artifact": {}}, "bot": {"packs": ["board"]}}"#,
            )],
            vec![want(
                "missing_capability",
                file("pack.json"),
                pointer("/needs/db"),
            )],
        ),
    ]);
}

#[test]
fn the_surface() {
    let mut rows = Vec::new();
    // Clax's own (also the pack name of Clax's own guides, `clax/packs`,
    // which no pack may take: crates/clax-bot/src/skills/builtin.rs), a
    // core surface, a prompt file's prefix, a TypeScript reserved word, a
    // reserved word in strict mode, a field of a run's step.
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
    rows.push(row(
        "D2: not a host's surface",
        vec![set(
            &file("surface.d.ts"),
            &replaced(&file("surface.d.ts"), "cards(): Promise", "cards(: Promise"),
        )],
        vec![want(
            "invalid_definition",
            file("surface.d.ts"),
            Place::Line(4),
        )],
    ));
    rows.push(row(
        "D2: a surface that charges",
        vec![set(
            &file("surface.d.ts"),
            &replaced(
                &file("surface.d.ts"),
                "not archived. @read",
                "not archived. @spend",
            ),
        )],
        // The line of the operation that charges.
        vec![want(
            "invalid_definition",
            file("surface.d.ts"),
            Place::Line(4),
        )],
    ));
    rows.push(row(
        "D3: a surface named apart from its directory",
        vec![set(
            &file("surface.d.ts"),
            &replaced(
                &file("surface.d.ts"),
                "declare const board:",
                "declare const boards:",
            ),
        )],
        vec![want("name_mismatch", file("surface.d.ts"), Place::Whole)],
    ));
    run(rows);
}

#[test]
fn who_answers() {
    let page = |list: &str| {
        set(
            &file("pack.json"),
            &manifest_with("\"page\": [\"selection\"]", &format!("\"page\": {list}")),
        )
    };
    run(vec![
        row(
            "E1: page names no operation",
            vec![page(r#"["selection", "remove"]"#)],
            vec![want(
                "unknown_operation",
                file("pack.json"),
                pointer("/page/1"),
            )],
        ),
        row(
            "E2: page lists a @waits operation",
            vec![page(r#"["selection", "ask"]"#)],
            vec![want(
                "page_lists_waits",
                file("pack.json"),
                pointer("/page/1"),
            )],
        ),
        row(
            "E3: the library answers, and there is no lib.js",
            vec![del(&file(LIB))],
            vec![want("missing_file", file(LIB), Place::Whole)],
        ),
        row(
            "E4 and H7: the page answers everything, and there is a lib.js",
            vec![page(r#"["selection", "cards", "move", "columns.list"]"#)],
            vec![
                want("unexpected_file", file(LIB), Place::Whole),
                want(
                    "not_library_operation",
                    file("cases/move-archived.json"),
                    pointer("/test"),
                ),
                want(
                    "not_library_operation",
                    file("cases/move-to-doing.json"),
                    pointer("/test"),
                ),
            ],
        ),
        row(
            "the page answers everything, and there is no library and no case: valid",
            vec![
                page(r#"["selection", "cards", "move", "columns.list"]"#),
                del(&file(LIB)),
                del(&file("cases/move-archived.json")),
                del(&file("cases/move-to-doing.json")),
            ],
            vec![],
        ),
        row(
            "E5: lib.js does not parse",
            vec![set(
                &file(LIB),
                &replaced(&file(LIB), "let cursor = null;", "let cursor = ;"),
            )],
            vec![want("library_syntax", file(LIB), Place::Line(6))],
        ),
        row(
            "E5: a name exported twice",
            lib_with("export { cards };").0,
            vec![want("library_syntax", file(LIB), lib_with("").1)],
        ),
        row(
            "E7: an operation with no export",
            vec![set(
                &file(LIB),
                &replaced(
                    &file(LIB),
                    "export { listColumns as \"columns.list\" };\n",
                    "",
                ),
            )],
            vec![want("missing_export", file(LIB), Place::Whole)],
        ),
        row(
            "E7: an operation exported under its last name only",
            vec![set(
                &file(LIB),
                &replaced(
                    &file(LIB),
                    "export { listColumns as \"columns.list\" };",
                    "export { listColumns as list };",
                ),
            )],
            vec![want("missing_export", file(LIB), Place::Whole)],
        ),
        row(
            "E8: an export of no operation",
            lib_with("export async function extra() {}").0,
            vec![want("unexpected_export", file(LIB), lib_with("").1)],
        ),
        row(
            "E8: an export of an operation the page answers",
            lib_with("export async function selection() {}").0,
            vec![want("unexpected_export", file(LIB), lib_with("").1)],
        ),
        row(
            "E9: a library operation whose result holds Content",
            vec![set(
                &file("surface.d.ts"),
                &replaced(
                    &file("surface.d.ts"),
                    "cards(): Promise<Card[]>",
                    "cards(): Promise<Content[]>",
                ),
            )],
            vec![want("library_content", file("surface.d.ts"), Place::Whole)],
        ),
        row(
            "E9: an Image reached through an interface",
            vec![set(
                &file("surface.d.ts"),
                &replaced(
                    &file("surface.d.ts"),
                    "  column: string;\n}",
                    "  column: string;\n  shot?: Image;\n}",
                ),
            )],
            vec![want("library_content", file("surface.d.ts"), Place::Whole)],
        ),
    ]);
}

/// Every refusal of section 8.3, each one line added to the example's
/// library, refused `library_module` at that line.
#[test]
fn module_syntax_a_library_may_not_use() {
    let mut rows = Vec::new();
    for (what, line) in [
        ("an import declaration", "import x from \"./x.js\";"),
        ("an import for its effect", "import \"./x.js\";"),
        (
            "an import of a namespace",
            "import * as ns from \"./x.js\";",
        ),
        ("import()", "const later = import(\"./x.js\");"),
        ("import.meta", "const here = import.meta.url;"),
        (
            "export default of a function",
            "export default async function () {}",
        ),
        ("export default of an expression", "export default 1;"),
        (
            "export of a function as default",
            "export { cards as default };",
        ),
        ("export * from", "export * from \"./x.js\";"),
        ("export * as from", "export * as ns from \"./x.js\";"),
        ("export { } from", "export { a } from \"./x.js\";"),
        ("export const", "export const f = async () => 1;"),
        ("export let", "export let n = 1;"),
        ("export var", "export var n = 1;"),
        ("export class", "export class Board {}"),
        (
            "an exported function that is not async",
            "export function f() {}",
        ),
        (
            "an exported async generator",
            "export async function* f() {}",
        ),
        (
            "an export clause naming an async arrow",
            "const g = async () => 1; export { g };",
        ),
        (
            "an export clause naming a class",
            "class K {} export { K };",
        ),
        (
            "an export clause naming an async generator",
            "async function* h() {} export { h };",
        ),
        (
            "an export clause naming a function that is not async",
            "function s() {} export { s };",
        ),
        ("a top-level binding named JSON", "const JSON = {};"),
        ("a top-level binding named clax", "let clax = null;"),
        (
            "a var named clax in a block, which binds at the top level",
            "if (true) { var clax = null; }",
        ),
        ("a top-level function named JSON", "function JSON() {}"),
    ] {
        let (edits, at) = lib_with(line);
        rows.push(row(
            what,
            edits,
            vec![want("library_module", file(LIB), at)],
        ));
    }
    // Read as operators by a module and as a comment by the sandbox's
    // script (8.3): refused.
    for (what, line) in [
        ("an HTML-like comment", "<!-- a comment"),
        ("<!-- inside an expression", "const lt = 1 <!--x;"),
    ] {
        let (edits, at) = lib_with(line);
        rows.push(row(
            what,
            edits,
            vec![want("library_module", file(LIB), at)],
        ));
    }
    // A module never takes `-->` at a line's start: a syntax error.
    let (edits, at) = lib_with("  --> a comment");
    rows.push(row(
        "--> at a line's start",
        edits,
        vec![want("library_syntax", file(LIB), at)],
    ));
    rows.push(row(
        "a hashbang line",
        vec![set(
            &file(LIB),
            &format!(
                "#!/usr/bin/env node\n{}",
                String::from_utf8(board()[&file(LIB)].clone()).unwrap()
            ),
        )],
        vec![want("library_module", file(LIB), Place::Line(1))],
    ));
    // What parsing as a module refuses already (`library_syntax`).
    for (what, line) in [
        ("a top-level return", "return 1;"),
        ("with", "with (Math) { max(1, 2); }"),
        (
            "with inside a function",
            "async function w() { with (Math) { return max(1, 2); } }",
        ),
        ("delete of a plain name", "let gone = 1; delete gone;"),
        ("a legacy octal literal", "const n = 010;"),
        ("a decimal with a leading zero", "const n = 08;"),
        ("a legacy octal escape", "const s = \"a\\01\";"),
        ("an escape of 8", "const s = \"\\8\";"),
        ("new.target at the top level", "const t = new.target;"),
    ] {
        let (edits, at) = lib_with(line);
        rows.push(row(
            what,
            edits,
            vec![want("library_syntax", file(LIB), at)],
        ));
    }
    run(rows);
}

#[test]
fn entries_against_the_surface() {
    let case = |from: &str, to: &str| {
        set(
            &file("cases/move-archived.json"),
            &replaced(&file("cases/move-archived.json"), from, to),
        )
    };
    run(vec![
        row(
            "F7: an about pattern that matches nothing",
            vec![set(
                &file("skills/wip-limits.json"),
                &replaced(
                    &file("skills/wip-limits.json"),
                    "\"board.move\"",
                    "\"board.columns\"",
                ),
            )],
            vec![want(
                "pattern_matches_nothing",
                file("skills/wip-limits.json"),
                pointer("/about/0"),
            )],
        ),
        row(
            "G5: a kind the surface does not have",
            vec![set(
                &file("agents/groomer.json"),
                &replaced(&file("agents/groomer.json"), "\"task\"", "\"chore\""),
            )],
            vec![want(
                "unknown_kind",
                file("agents/groomer.json"),
                pointer("/kind"),
            )],
        ),
        row(
            "G8: an allow pattern of another pack",
            vec![set(
                &file("agents/groomer.json"),
                &replaced(
                    &file("agents/groomer.json"),
                    "\"board.columns.list\"",
                    "\"tasks.*\"",
                ),
            )],
            vec![want(
                "pattern_matches_nothing",
                file("agents/groomer.json"),
                pointer("/allow/2"),
            )],
        ),
        row(
            "H6: a test of no operation",
            vec![case("\"board.move\"", "\"board.remove\"")],
            vec![want(
                "unknown_operation",
                file("cases/move-archived.json"),
                pointer("/test"),
            )],
        ),
        row(
            "H6: a test of another pack's operation",
            vec![case("\"board.move\"", "\"tasks.move\"")],
            vec![want(
                "unknown_operation",
                file("cases/move-archived.json"),
                pointer("/test"),
            )],
        ),
        row(
            "H7: a test of an operation the page answers",
            vec![case("\"board.move\"", "\"board.selection\"")],
            vec![want(
                "not_library_operation",
                file("cases/move-archived.json"),
                pointer("/test"),
            )],
        ),
        row(
            "H10: arguments the operation refuses",
            vec![case("[\"c1\", \"Doing\"]", "[\"c1\"]")],
            vec![want(
                "invalid_args",
                file("cases/move-archived.json"),
                pointer("/args"),
            )],
        ),
        row(
            "H10: an argument of the wrong type",
            vec![case("[\"c1\", \"Doing\"]", "[\"c1\", 2]")],
            vec![want(
                "invalid_args",
                file("cases/move-archived.json"),
                pointer("/args"),
            )],
        ),
        row(
            "H11: a result the result type refuses",
            vec![set(
                &file("cases/move-to-doing.json"),
                &replaced(
                    &file("cases/move-to-doing.json"),
                    "\"result\": { \"id\": \"c1\", \"title\": \"Write the spec\", \"column\": \"Doing\" }",
                    "\"result\": { \"id\": \"c1\" }",
                ),
            )],
            vec![want(
                "invalid_result",
                file("cases/move-to-doing.json"),
                pointer("/expect/result"),
            )],
        ),
        row(
            "H12: an error the operation does not declare",
            vec![case("\"not_found\"", "\"declined\"")],
            vec![want(
                "undeclared_error",
                file("cases/move-archived.json"),
                pointer("/expect/error"),
            )],
        ),
        row(
            "a code every library call may end with is not undeclared",
            vec![case("\"not_found\"", "\"provider_error\"")],
            vec![],
        ),
    ]);
}

/// A pack refused anywhere has no hash, and is not valid; a valid pack
/// carries what a later step runs.
#[test]
fn only_a_valid_pack_has_a_hash() {
    let files = board();
    let r = check(&files, &Settings::default());
    let [v] = r.valid.as_slice() else {
        panic!("one valid pack: {:?}", r.refusals)
    };
    assert_eq!(v.surface.name(), "board");
    assert_eq!(
        v.answerers.library,
        ["cards", "move", "columns.list"].map(String::from)
    );
    assert_eq!(
        v.answerers.page.iter().collect::<Vec<_>>(),
        ["ask", "selection"]
    );
    assert_eq!(
        v.library_functions(),
        [
            ("cards", "cards"),
            ("move", "move"),
            ("columns.list", "listColumns")
        ]
    );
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
