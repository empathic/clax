//! The library (section 8): its exports and the transform of 8.4, held
//! against the reference's own example and the sandbox's body check.

use super::{board, check};
use crate::{
    BODY_PREFIX, MODULE_PREFIX, Place, Settings, library_body, page_module, read_library,
    strip_exports,
};
use serde_json::{Value, json};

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

/// The first line and the last of the body for `board.move("c1",
/// "Doing")`, as section 8.4 lists them.
#[test]
fn the_body_is_the_reference_s() {
    let lib = read_library(&board_lib()).unwrap();
    let body = lib.body("move", &[json!("c1"), json!("Doing")]).unwrap();
    let lines: Vec<&str> = body.lines().collect();
    assert_eq!(
        lines[0],
        "\"use strict\"; // The board's library: one call of one operation per fresh sandbox."
    );
    assert_eq!(
        *lines.last().unwrap(),
        r#"return await move(...JSON.parse("[\"c1\",\"Doing\"]"));"#
    );
    assert!(body.ends_with(");\n"));
    assert_eq!(BODY_PREFIX.len(), 14);
    // Line N of lib.js is line N of the body.
    let text = board_lib();
    for (n, line) in text.lines().enumerate().skip(1) {
        if !line.starts_with("export") {
            assert_eq!(lines[n], line);
        }
    }
    assert!(lib.body("selection", &[]).is_none());
}

/// The arguments reach the call through `JSON.parse`, written as a
/// string literal: quotes, backslashes, control characters, a line
/// separator and a `__proto__` key stay data.
#[test]
fn the_arguments_are_a_string_literal() {
    let args = [
        json!({"__proto__": {"x": 1}, "q": "a\"b\\c\nd\u{1}\u{2028}"}),
        Value::Null,
    ];
    let body = library_body("", "f", &args);
    assert_eq!(
        body,
        "\"use strict\"; \nreturn await f(...JSON.parse(\"[{\\\"__proto__\\\":{\\\"x\\\":1},\\\"q\\\":\\\"a\\\\\\\"b\\\\\\\\c\\\\nd\\\\u0001\u{2028}\\\"},null]\"));\n"
    );
}

/// Every body the example's operations give passes the sandbox's own
/// check of a script's code, and so do those of libraries in the forms
/// 8.1 takes.
#[test]
fn every_body_passes_the_sandbox_s_check() {
    let report = check(&board(), &Settings::default());
    let pack = &report.valid[0];
    for (op, _) in pack.library_functions() {
        let body = pack
            .library_body(op, &[json!("c1"), json!("Doing")])
            .unwrap();
        clax_bot_sandbox::check_body(&body).unwrap_or_else(|e| panic!("{op}: {e:?}\n{body}"));
    }
    for text in [
        "export async function f() { return 1; }\n",
        "const x = await Promise.resolve(1);\nasync function g() { return x; }\nexport { g as \"a.b\" };\n",
        "\"use strict\";\nlet n = 0;\nexport async function f() { return ++n; }\n",
        "async function g() {}\nexport {\n  g as \"a.b\",\n  g as c\n}\n",
        // Non-ASCII text before an export, a clause over lines, its `;`
        // on a later line, one function exported twice.
        "// Größe: 50 € — 日本\nconst s = \"é\";\nasync function h(a, b) { return [a, b, s]; }\nexport {\n  h as one,\n  h as \"two.three\"\n}\n;\nexport async function four(x) { return x; }\n",
    ] {
        let lib = read_library(text).unwrap();
        for name in lib.exports().keys() {
            let args = [
                json!("c1"),
                json!({"__proto__": {"x": "é"}, "n": 1.5}),
                Value::Null,
            ];
            let body = lib.body(name, &args).unwrap();
            // S′ ends with its own line feed; the call line follows a blank one.
            assert_eq!(body.lines().count(), text.lines().count() + 2, "{body}");
            clax_bot_sandbox::check_body(&body).unwrap_or_else(|e| panic!("{e:?}\n{body}"));
        }
    }
}

/// The page's module (section 8.11) and the sandbox's body (8.4) run
/// the same text: S′ after a first-line prefix, then a call line. Line N
/// of `lib.js` is line N of both, and the module parses as a module.
#[test]
fn the_page_module_and_the_sandbox_body_agree() {
    let lib = read_library(&board_lib()).unwrap();
    let module = lib.page_module();
    let body = lib.body("move", &[json!("c1"), json!("Doing")]).unwrap();
    let stripped = lib.stripped();
    assert_eq!(&module[MODULE_PREFIX.len()..][..stripped.len()], stripped);
    assert_eq!(&body[BODY_PREFIX.len()..][..stripped.len()], stripped);
    let lines: Vec<&str> = module.lines().collect();
    assert_eq!(
        lines[0],
        "export default async function (clax) { // The board's library: one call of one operation per fresh sandbox."
    );
    let n = stripped.lines().count();
    // S′ ends with its own line feed; the call line follows a blank one,
    // as in the body.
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
    // A module, with no early error the parser reports.
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, &module, oxc_span::SourceType::mjs()).parse();
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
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
