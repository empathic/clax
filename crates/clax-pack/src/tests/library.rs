//! The library (section 8): its exports and the transform of 8.4, held
//! against the reference's own example and the sandbox's body check.

use super::{board, check};
use crate::{
    MODULE_PREFIX, Place, Settings, page_module, read_library, service_module, strip_exports,
};

fn board_lib() -> String {
    String::from_utf8(board()["packs/board/lib.js"].clone()).unwrap()
}

#[test]
fn the_example_s_exports_are_bound_to_their_functions() {
    let lib = read_library(&board_lib()).unwrap();
    let exports: Vec<(&str, &str, usize)> = lib
        .exports()
        .iter()
        .map(|(name, e)| (name.as_str(), e.local.as_str(), e.line))
        .collect();
    assert_eq!(
        exports,
        [
            ("cards", "cards", 19),
            ("columns.list", "listColumns", 69),
            ("move", "move", 24),
        ]
    );
}

/// S′ blanks the export syntax byte for byte and keeps every other
/// byte: the same length, the same lines, as section 8.4 shows.
#[test]
fn the_stripped_text_keeps_every_line_where_it_was() {
    let text = board_lib();
    let stripped = strip_exports(&text).unwrap();
    assert_eq!(stripped.len(), text.len());
    let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), stripped.lines().collect());
    assert_eq!(a.len(), b.len());
    for (was, is) in a.iter().zip(&b) {
        match *was {
            "export async function move(id, to) {" => {
                assert_eq!(*is, "       async function move(id, to) {");
            }
            "export async function cards() {" => {
                assert_eq!(*is, "       async function cards() {");
            }
            "export { listColumns as \"columns.list\" };" => {
                assert_eq!(*is, " ".repeat(was.len()));
            }
            _ => assert_eq!(was, is),
        }
    }
}

/// An export clause over several lines keeps its line feeds; the bytes
/// of a character inside a comment become as many spaces.
#[test]
fn a_clause_over_lines_keeps_its_line_feeds() {
    let text = "async function a() {}\nasync function b() {}\nexport {\n  a, /* é */\n  b as \"x.y\",\n};\n";
    let lib = read_library(text).unwrap();
    let blank = |n: usize| " ".repeat(n);
    assert_eq!(
        lib.stripped(),
        format!(
            "async function a() {{}}\nasync function b() {{}}\n{}\n{}\n{}\n{}\n",
            blank("export {".len()),
            blank("  a, /* é */".len()),
            blank("  b as \"x.y\",".len()),
            blank("};".len()),
        )
    );
    assert_eq!(lib.local("x.y"), Some("b"));
    assert_eq!(lib.exports()["a"].line, 4);
}

/// Whether `text` parses as a module with no early error the parser
/// reports.
fn parses_as_a_module(text: &str) {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, text, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "{:?}\n{text}",
        parsed.diagnostics
    );
}

/// The module a service loads for the example (section 8.4): S′, then
/// the default export of its operations; line N of `lib.js` is line N of
/// the module, and the module, with the statement an engine writes
/// before its first line, parses as a module.
#[test]
fn the_service_module_is_the_reference_s() {
    let lib = read_library(&board_lib()).unwrap();
    let module = lib.service_module();
    let stripped = lib.stripped();
    assert_eq!(&module[..stripped.len()], stripped);
    let lines: Vec<&str> = module.lines().collect();
    assert_eq!(
        *lines.last().unwrap(),
        r#"export default { __proto__: null, "cards": cards, "columns.list": listColumns, "move": move };"#
    );
    assert_eq!(lines.len(), stripped.lines().count() + 2);
    for (n, line) in board_lib().lines().enumerate() {
        if !line.starts_with("export") {
            assert_eq!(lines[n], line);
        }
    }
    parses_as_a_module(&format!(
        "const clax = __claxPack(\"board\", \"t\"); {module}"
    ));
    assert_eq!(
        service_module("", &Default::default()),
        "\nexport default { __proto__: null,  };\n"
    );
}

/// Every library in the forms 8.1 takes makes a module that parses.
#[test]
fn every_service_module_parses_as_a_module() {
    let report = check(&board(), &Settings::default());
    parses_as_a_module(&report.valid[0].service_module().unwrap());
    for text in [
        "export async function f() { return 1; }\n",
        "const x = await Promise.resolve(1);\nasync function g() { return x; }\nexport { g as \"a.b\" };\n",
        "\"use strict\";\nlet n = 0;\nexport async function f() { return ++n; }\n",
        "async function g() {}\nexport {\n  g as \"a.b\",\n  g as c\n}\n",
        // Non-ASCII text before an export, a clause over lines, its `;`
        // on a later line, one function exported twice.
        "// Größe: 50 € — 日本\nconst s = \"é\";\nasync function h(a, b) { return [a, b, s]; }\nexport {\n  h as one,\n  h as \"two.three\"\n}\n;\nexport async function four(x) { return x; }\n",
    ] {
        let module = read_library(text).unwrap().service_module();
        assert_eq!(module.lines().count(), text.lines().count() + 2, "{module}");
        parses_as_a_module(&format!("const clax = __claxPack(\"p\", \"t\"); {module}"));
    }
}

/// The page's module (section 8.11) and the service's (8.4) hold the
/// same text: S′, after a first-line prefix in the page's. Line N of
/// `lib.js` is line N of both, and the page's module parses as a module.
#[test]
fn the_page_module_and_the_service_module_agree() {
    let lib = read_library(&board_lib()).unwrap();
    let module = lib.page_module();
    let stripped = lib.stripped();
    assert_eq!(&module[MODULE_PREFIX.len()..][..stripped.len()], stripped);
    assert_eq!(&lib.service_module()[..stripped.len()], stripped);
    let lines: Vec<&str> = module.lines().collect();
    assert_eq!(
        lines[0],
        "export default async function (clax) { // The board's library: one call of one operation per fresh sandbox."
    );
    let n = stripped.lines().count();
    // S′ ends with its own line feed; the call line follows a blank one.
    assert_eq!(lines.len(), n + 4, "{module}");
    assert_eq!(lines[n], "");
    assert_eq!(
        lines[n + 1],
        r#"switch (arguments[1]) { case "cards": return await cards(...arguments[2]); case "columns.list": return await listColumns(...arguments[2]); case "move": return await move(...arguments[2]); }"#
    );
    assert_eq!(
        lines[n + 2],
        r#"throw new TypeError("no library operation " + arguments[1]);"#
    );
    assert_eq!(lines[n + 3], "}");
    assert_eq!(lines.len(), n + 4);
    for (k, line) in board_lib().lines().enumerate().skip(1) {
        if !line.starts_with("export") {
            assert_eq!(lines[k], line);
        }
    }
    parses_as_a_module(&module);
    assert_eq!(page_module("", &Default::default()).lines().count(), 4);
}

#[test]
fn a_refusal_names_its_line_and_what_8_3_refuses() {
    let fail = read_library("async function f() {}\n\nexport { f as default };\n").unwrap_err();
    assert_eq!(fail.code.as_str(), "library_module");
    assert_eq!(fail.at, Place::Line(3));
    assert!(fail.message.contains("export default"), "{}", fail.message);
    let fail = read_library("let JSON = 1;\nimport x from \"y\";\n").unwrap_err();
    // The first construct, by where it is.
    assert_eq!(fail.at, Place::Line(1));
    assert!(fail.message.contains("`JSON`"), "{}", fail.message);
    let fail = read_library("export async function f() {\n").unwrap_err();
    assert_eq!(fail.code.as_str(), "library_syntax");
}
