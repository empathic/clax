//! The page module (section 6.1): `lib.js`'s exports, each module's text
//! with its import and export syntax blanked, and the one module the page
//! runs of them, where each module keeps its lines.

use super::refusals::file;
use super::{board, check};
use crate::{MODULE_PREFIX, Place, Settings, read_module};
use std::collections::BTreeMap;

fn board_file(rel: &str) -> String {
    String::from_utf8(board()[&file(rel)].clone()).unwrap()
}

#[test]
fn the_example_s_exports_are_bound_to_their_functions() {
    let lib = read_module(&board_file("lib.js")).unwrap();
    let exports: Vec<(&str, &str, usize)> = lib
        .exports()
        .iter()
        .map(|(name, e)| (name.as_str(), e.local.as_str(), e.line))
        .collect();
    assert_eq!(
        exports,
        [
            ("cards", "cards", 6),
            ("columns.list", "listColumns", 56),
            ("move", "move", 10),
        ]
    );
}

/// A module's text keeps every byte but its imports' and its export
/// syntax's: the same length, the same lines.
#[test]
fn the_stripped_text_keeps_every_line_where_it_was() {
    for rel in ["lib.js", "docs.js", "rules/wip.js"] {
        let text = board_file(rel);
        let m = read_module(&text).unwrap();
        let stripped = m.stripped();
        assert_eq!(stripped.len(), text.len(), "{rel}");
        let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), stripped.lines().collect());
        assert_eq!(a.len(), b.len(), "{rel}");
        for (was, is) in a.iter().zip(&b) {
            if was.starts_with("import ") || was.starts_with("export {") {
                assert_eq!(*is, " ".repeat(was.len()), "{rel}");
            } else if let Some(rest) = was.strip_prefix("export ") {
                assert_eq!(*is, format!("       {rest}"), "{rel}");
            } else {
                assert_eq!(was, is, "{rel}");
            }
        }
    }
}

/// An export clause over several lines keeps its line feeds; the bytes
/// of a character inside a comment become as many spaces.
#[test]
fn a_clause_over_lines_keeps_its_line_feeds() {
    let text = "async function a() {}\nasync function b() {}\nexport {\n  a, /* é */\n  b as \"x.y\",\n};\n";
    let m = read_module(text).unwrap();
    let blank = |n: usize| " ".repeat(n);
    assert_eq!(
        m.stripped(),
        format!(
            "async function a() {{}}\nasync function b() {{}}\n{}\n{}\n{}\n{}\n",
            blank("export {".len()),
            blank("  a, /* é */".len()),
            blank("  b as \"x.y\",".len()),
            blank("};".len()),
        )
    );
    assert_eq!(m.local("x.y"), Some("b"));
    assert_eq!(m.exports()["a"].line, 4);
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

/// The library of a pack whose `lib.js` is `lib` and whose other modules
/// are `others`, by path from its directory.
fn library_of(lib: &str, others: &[(&str, &str)]) -> crate::Library {
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files.insert(
        "clax.json".into(),
        br#"{"capabilities": {}, "packs": ["p"]}"#.to_vec(),
    );
    files.insert(
        "packs/p/pack.json".into(),
        b"{\"clax_pack\": \"1.0\"}\n".to_vec(),
    );
    let read = read_module(lib).unwrap();
    // Operations of any arity: each takes an optional argument of any
    // type, as a check of the library's shape needs.
    let mut surface = String::from("/** A pack. */\ndeclare const p: {\n");
    let mut spaces: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for name in read.exports().keys() {
        match name.split_once('.') {
            None => surface.push_str(&format!(
                "  /** An operation. @read */\n  {name}(a?: unknown, b?: unknown): Promise<unknown>;\n"
            )),
            Some((ns, op)) => spaces.entry(ns).or_default().push(op),
        }
    }
    for (ns, ops) in spaces {
        surface.push_str(&format!("  /** A namespace. */\n  {ns}: {{\n"));
        for op in ops {
            surface.push_str(&format!(
                "    /** An operation. @read */\n    {op}(a?: unknown, b?: unknown): Promise<unknown>;\n"
            ));
        }
        surface.push_str("  };\n");
    }
    surface.push_str("};\n");
    files.insert("packs/p/surface.d.ts".into(), surface.into_bytes());
    files.insert("packs/p/lib.js".into(), lib.as_bytes().to_vec());
    for (path, text) in others {
        files.insert(format!("packs/p/{path}"), text.as_bytes().to_vec());
    }
    let r = check(&files, &Settings::default());
    assert!(r.ok(), "{:#?}", r.refusals);
    r.valid[0].library.clone().expect("a library")
}

/// A library of `lib.js` alone: the async function's first line holds
/// `lib.js`'s, then its lines, the call line, the throw line and the
/// closing brace; it parses as a module.
#[test]
fn the_page_module_of_lib_js_alone() {
    let text = "// The board.\nasync function listColumns() { return []; }\nexport async function move(id, to) { return [id, to]; }\nexport async function cards() { return []; }\nexport { listColumns as \"columns.list\" };\n";
    let lib = library_of(text, &[]);
    let page = lib.page_module();
    let module = &page.text;
    let stripped = lib.modules()["lib.js"].stripped();
    assert_eq!(&module[MODULE_PREFIX.len()..][..stripped.len()], stripped);
    let lines: Vec<&str> = module.lines().collect();
    assert_eq!(
        lines[0],
        "export default async function (clax) { // The board."
    );
    let n = stripped.lines().count();
    // The text ends with its own line feed; the call line follows a blank
    // one.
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
    assert_eq!(page.modules.len(), 1);
    assert_eq!(
        (
            page.modules[0].path.as_str(),
            page.modules[0].line,
            page.modules[0].lines
        ),
        ("lib.js", 1, n)
    );
    parses_as_a_module(module);
}

/// The example's page module: every module, after `lib.js`'s text, in the
/// order they run; line `N` of each is the page module's line
/// `line + N - 1`, its first line after the module's own prefix; and it
/// parses as a module.
#[test]
fn the_example_s_page_module_keeps_each_module_s_lines() {
    let r = check(&board(), &Settings::default());
    let page = r.valid[0].page_module().unwrap();
    let lines: Vec<&str> = page.text.lines().collect();
    for m in &page.modules {
        let text = board_file(&m.path);
        let stripped = r.valid[0].library.as_ref().unwrap().modules()[&m.path]
            .stripped()
            .to_string();
        assert_eq!(m.lines, text.lines().count(), "{}", m.path);
        for (k, line) in stripped.lines().enumerate() {
            let at = lines[m.line - 1 + k];
            if k == 0 {
                assert!(at.ends_with(line), "{}: {at:?} ends with {line:?}", m.path);
            } else {
                assert_eq!(at, line, "{}:{}", m.path, k + 1);
            }
        }
    }
    assert_eq!(
        lines[0],
        "export default async function (clax) { const __claxM1 = await __claxModule1(); const __claxM2 = await __claxModule2(); const { [\"allDocs\"]: allDocs, [\"asCard\"]: asCard, [\"live\"]: live } = __claxM1; const { [\"overLimit\"]: overLimit } = __claxM2; // The board's operations. Reading the documents is docs.js's, and a"
    );
    assert_eq!(
        lines[59],
        "async function __claxModule1() { // The board's documents as its operations read them."
    );
    assert_eq!(
        lines[82],
        "return { __proto__: null, [\"allDocs\"]: allDocs, [\"asCard\"]: asCard, [\"live\"]: live };"
    );
    assert_eq!(
        lines[84],
        "async function __claxModule2() { const { [\"live\"]: live } = __claxM1; // A column's work-in-progress limit: the most cards that are not"
    );
    assert_eq!(*lines.last().unwrap(), "}");
    parses_as_a_module(&page.text);
}

/// Every library in the forms section 5 takes makes a module that parses,
/// whatever its modules export and import.
#[test]
fn every_page_module_parses_as_a_module() {
    for (lib, others) in [
        ("export async function f() { return 1; }\n", vec![]),
        (
            "const x = await Promise.resolve(1);\nasync function g() { return x; }\nexport { g as \"a.b\" };\n",
            vec![],
        ),
        (
            "import { k, \"odd name\" as odd } from \"./k.js\";\nimport * as all from \"./sub/all.js\";\nimport \"./side.js\";\nexport async function f() { return [k, odd, all.z]; }\n",
            vec![
                (
                    "k.js",
                    "export const k = 1;\nconst o = 2;\nexport { o as \"odd name\" };\n",
                ),
                (
                    "sub/all.js",
                    "import { k } from \"../k.js\";\nexport class Z {}\nexport const z = k + 1;\nexport function* gen() {}\n",
                ),
                ("side.js", "globalThis.sideRan = true;\n"),
            ],
        ),
        (
            "// Größe: 50 € — 日本\nimport { s } from \"./s.js\";\nasync function h(a, b) { return [a, b, s]; }\nexport {\n  h as one,\n  h as \"two.three\"\n}\n;\nexport async function four(x) { return x; }\n",
            vec![("s.js", "export const s = \"é\";\n")],
        ),
    ] {
        let lib = library_of(lib, &others);
        let page = lib.page_module();
        parses_as_a_module(&page.text);
        assert_eq!(page.modules.len(), others.len() + 1);
    }
}

#[test]
fn a_refusal_names_its_line_and_what_section_5_4_refuses() {
    let fail = read_module("async function f() {}\n\nexport { f as default };\n").unwrap_err();
    assert_eq!(fail.code.as_str(), "library_module");
    assert_eq!(fail.at, Place::Line(3));
    assert!(fail.message.contains("export default"), "{}", fail.message);
    let fail = read_module("let JSON = 1;\nimport(\"y\");\n").unwrap_err();
    // The first construct, by where it is.
    assert_eq!(fail.at, Place::Line(1));
    assert!(fail.message.contains("`JSON`"), "{}", fail.message);
    let fail = read_module("let a = 1;\nconst b = import.meta;\n").unwrap_err();
    assert_eq!(
        (fail.code.as_str(), &fail.at),
        ("import_meta", &Place::Line(2))
    );
    let fail = read_module("export async function f() {\n").unwrap_err();
    assert_eq!(fail.code.as_str(), "library_syntax");
}
