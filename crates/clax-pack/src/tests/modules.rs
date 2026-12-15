//! A pack's modules (section 5): what each may hold, where its imports
//! lead, and the graph they make. Each refusal names the module's own
//! file and the line that decides it.

use super::refusals::{file, row, row_under, run, set, settings, want};
use super::{board, check};
use crate::{Bindings, Code, Kind, Place, Settings, read_module, resolve};
use std::collections::{BTreeMap, BTreeSet};

/// The example's `lib.js` with `line` put first, and its lines below
/// it.
fn lib_first(line: &str) -> String {
    let text = String::from_utf8(board()[&file("lib.js")].clone()).unwrap();
    format!("{line}\n{text}")
}

/// The modules of a pack, as `resolve` is given them.
fn modules(paths: &[&str]) -> BTreeSet<String> {
    paths.iter().map(|p| (*p).to_string()).collect()
}

#[test]
fn a_specifier_resolves_within_the_pack_or_is_refused_by_its_kind() {
    let pack = modules(&["lib.js", "docs.js", "rules/wip.js", "rules/a/b.js"]);
    for (from, spec, to) in [
        ("lib.js", "./docs.js", "docs.js"),
        ("lib.js", "./rules/wip.js", "rules/wip.js"),
        ("lib.js", "./rules/./wip.js", "rules/wip.js"),
        ("rules/wip.js", "../docs.js", "docs.js"),
        ("rules/wip.js", "./a/b.js", "rules/a/b.js"),
        ("rules/a/b.js", "../../lib.js", "lib.js"),
        ("rules/a/b.js", "../wip.js", "rules/wip.js"),
        ("lib.js", "./rules/../docs.js", "docs.js"),
    ] {
        assert_eq!(
            resolve(from, spec, &pack).as_deref(),
            Ok(to),
            "{from} {spec}"
        );
    }
    for (from, spec, code) in [
        ("lib.js", "https://example.com/x.js", Code::ImportUrl),
        ("lib.js", "node:fs", Code::ImportUrl),
        ("lib.js", "data:text/javascript,1", Code::ImportUrl),
        ("lib.js", "//example.com/x.js", Code::ImportUrl),
        ("lib.js", "lodash", Code::ImportBare),
        ("lib.js", "docs.js", Code::ImportBare),
        ("lib.js", "@scope/pkg", Code::ImportBare),
        ("lib.js", "/packs/board/docs.js", Code::ImportOutside),
        ("lib.js", "../notes/lib.js", Code::ImportOutside),
        ("rules/wip.js", "../../board/docs.js", Code::ImportOutside),
        ("lib.js", "./nope.js", Code::MissingModule),
        ("lib.js", "./docs", Code::MissingModule),
        ("lib.js", "./pack.json", Code::MissingModule),
        ("lib.js", ".//docs.js", Code::MissingModule),
        ("lib.js", "./docs.js?x", Code::MissingModule),
    ] {
        let got = resolve(from, spec, &pack).map_err(|(c, _)| c);
        assert_eq!(got, Err(code), "{from} {spec}");
    }
    let (_, message) = resolve("lib.js", "./docs", &pack).unwrap_err();
    assert!(message.contains("`./docs.js`?"), "{message}");
}

#[test]
fn imports_that_leave_the_pack_are_refused_at_their_line() {
    let docs = file("docs.js");
    let docs_text = String::from_utf8(board()[&docs].clone()).unwrap();
    let docs_with = |line: &str| format!("// The board.\n{line}\n{docs_text}");
    run(vec![
        row(
            "E5: a URL",
            vec![set(
                &docs,
                &docs_with("import { x } from \"https://example.com/x.js\";"),
            )],
            vec![want("import_url", docs.clone(), Place::Line(2))],
        ),
        row(
            "E5: a bare specifier",
            vec![set(&docs, &docs_with("import \"lodash\";"))],
            vec![want("import_bare", docs.clone(), Place::Line(2))],
        ),
        row(
            "E5: another pack's code",
            vec![set(
                &docs,
                &docs_with("import { move } from \"../tasks/lib.js\";"),
            )],
            vec![want("import_outside", docs.clone(), Place::Line(2))],
        ),
        row(
            "E5: from the site's root",
            vec![set(
                &docs,
                &docs_with("import * as x from \"/packs/board/lib.js\";"),
            )],
            vec![want("import_outside", docs.clone(), Place::Line(2))],
        ),
        row(
            "E5: no such module",
            vec![set(&docs, &docs_with("import { y } from \"./util.js\";"))],
            vec![want("missing_module", docs.clone(), Place::Line(2))],
        ),
        row(
            "E5: a file of the pack that is no module",
            vec![set(&docs, &docs_with("import \"./surface.d.ts\";"))],
            vec![want("missing_module", docs.clone(), Place::Line(2))],
        ),
        row(
            "E6: a name the module does not export",
            vec![set(
                &file("lib.js"),
                &lib_first("import { archived } from \"./docs.js\";"),
            )],
            vec![want("unknown_import", file("lib.js"), Place::Line(1))],
        ),
        row(
            "E4: a default import",
            vec![set(
                &file("lib.js"),
                &lib_first("import docs from \"./docs.js\";"),
            )],
            vec![want("library_module", file("lib.js"), Place::Line(1))],
        ),
        row(
            "E4: an import with attributes",
            vec![set(
                &file("lib.js"),
                &lib_first("import \"./docs.js\" with { type: \"js\" };"),
            )],
            vec![want("library_module", file("lib.js"), Place::Line(1))],
        ),
        row(
            "E4: dynamic import()",
            vec![set(
                &docs,
                &docs_with("export const load = () => import(\"./x.js\");"),
            )],
            vec![want("dynamic_import", docs.clone(), Place::Line(2))],
        ),
        row(
            "E4: import.meta",
            vec![set(&docs, &docs_with("export const at = import.meta.url;"))],
            vec![want("import_meta", docs.clone(), Place::Line(2))],
        ),
    ]);
}

#[test]
fn what_a_module_exports() {
    let wip = file("rules/wip.js");
    let wip_text = String::from_utf8(board()[&wip].clone()).unwrap();
    let wip_with = |line: &str| format!("{wip_text}{line}\n");
    run(vec![
        row(
            "a module exports const, function and class declarations",
            vec![set(
                &wip,
                &wip_with(
                    "export const A = 1, B = 2;\nexport class C {}\nexport function* g() {}\nconst d = 1;\nexport { d as \"d.e\" };",
                ),
            )],
            vec![],
        ),
        row(
            "E4: export let",
            vec![set(&wip, &wip_with("export let n = 0;"))],
            vec![want("library_module", wip.clone(), Place::Line(15))],
        ),
        row(
            "E4: an export clause naming a var",
            vec![set(&wip, &wip_with("var n = 0;\nexport { n };"))],
            vec![want("library_module", wip.clone(), Place::Line(16))],
        ),
        row(
            "E4: re-exporting an import",
            vec![set(&wip, &wip_with("export { live };"))],
            vec![want("library_module", wip.clone(), Place::Line(15))],
        ),
        row(
            "E4: a re-export from another module",
            vec![set(&wip, &wip_with("export { live } from \"../docs.js\";"))],
            vec![want("library_module", wip.clone(), Place::Line(15))],
        ),
        row(
            "E4: export default",
            vec![set(&wip, &wip_with("export default overLimit;"))],
            vec![want("library_module", wip.clone(), Place::Line(15))],
        ),
        row(
            "E4: a name the page module keeps",
            vec![set(&wip, &wip_with("const __claxM1 = 1;"))],
            vec![want("library_module", wip.clone(), Place::Line(15))],
        ),
        row(
            "E4: clax imported over",
            vec![set(
                &wip,
                &format!("import {{ live as clax }} from \"../docs.js\";\n{wip_text}"),
            )],
            vec![want("library_module", wip.clone(), Place::Line(1))],
        ),
        row(
            "E3: an imported name declared again",
            vec![set(&wip, &wip_with("const live = 1;"))],
            vec![want("library_syntax", wip.clone(), Place::Line(15))],
        ),
    ]);
}

#[test]
fn the_module_graph() {
    let lib = file("lib.js");
    let docs = file("docs.js");
    let docs_text = String::from_utf8(board()[&docs].clone()).unwrap();
    run(vec![
        row(
            "E7: two modules that import each other",
            vec![set(
                &docs,
                &format!("import {{ overLimit }} from \"./rules/wip.js\";\n{docs_text}"),
            )],
            // The walk enters docs.js first, from lib.js: the import that
            // closes the cycle is rules/wip.js's.
            vec![want("module_cycle", file("rules/wip.js"), Place::Line(3))],
        ),
        row(
            "E7: a module that imports itself",
            vec![set(&docs, &format!("import \"./docs.js\";\n{docs_text}"))],
            vec![want("module_cycle", docs.clone(), Place::Line(1))],
        ),
        row(
            "E7: a module that imports lib.js",
            vec![set(&docs, &format!("import \"./lib.js\";\n{docs_text}"))],
            vec![want("module_cycle", docs.clone(), Place::Line(1))],
        ),
        row(
            "E8: a module lib.js does not reach",
            vec![set(&file("rules/old.js"), "export const old = 1;\n")],
            vec![want("unused_module", file("rules/old.js"), Place::Whole)],
        ),
        row(
            "E8: a module that only an unused module imports",
            vec![
                set(&file("a.js"), "import \"./b.js\";\n"),
                set(&file("b.js"), "export const b = 1;\n"),
            ],
            vec![
                want("unused_module", file("a.js"), Place::Whole),
                want("unused_module", file("b.js"), Place::Whole),
            ],
        ),
        row(
            "E8 waits on every module read",
            vec![
                set(&file("a.js"), "export const a = (;\n"),
                set(&file("b.js"), "export const b = 1;\n"),
            ],
            vec![want("library_syntax", file("a.js"), Place::Line(1))],
        ),
        row(
            "a side-effect import and a namespace import",
            vec![
                set(&file("setup.js"), "globalThis.ready = true;\n"),
                set(
                    &lib,
                    &lib_first(
                        "import \"./setup.js\";\nimport * as rules from \"./rules/wip.js\";",
                    ),
                ),
            ],
            vec![],
        ),
        row_under(
            "B6: the limit holds every module, the unused too",
            settings(|s| s.modules = 3),
            vec![set(&file("rules/old.js"), "export const old = 1;\n")],
            vec![want("too_many_modules", "packs/board", Place::Whole)],
        ),
    ]);
    // A cycle through three modules names them in order, from where the
    // walk entered it, and is refused at the import that closes it.
    let mut files = board();
    files.insert(
        file("rules/wip.js"),
        format!(
            "import {{ cycle }} from \"./a.js\";\n{}",
            String::from_utf8(board()[&file("rules/wip.js")].clone()).unwrap()
        )
        .into_bytes(),
    );
    files.insert(
        file("rules/a.js"),
        b"import \"./wip.js\";\nexport const cycle = 1;\n".to_vec(),
    );
    let r = check(&files, &Settings::default());
    let got: Vec<(&str, &str, &Place, &str)> = r
        .refusals
        .iter()
        .map(|x| (x.code.as_str(), x.file.as_str(), &x.at, x.message.as_str()))
        .collect();
    assert_eq!(
        got,
        [(
            "module_cycle",
            "packs/board/rules/a.js",
            &Place::Line(1),
            "the modules import each other in a cycle: rules/wip.js → rules/a.js → rules/wip.js; a module runs after every module it imports, so none may import itself through others"
        )]
    );
}

/// What a module reads as: its imports with their lines and bindings,
/// and each export with what it binds.
#[test]
fn a_module_reads_as_its_imports_and_exports() {
    let m = read_module(
        "import { a, \"b c\" as d } from \"./x.js\";\nimport * as ns from \"./y.js\";\nimport \"./z.js\";\nimport {} from \"./w.js\";\nexport const e = 1;\nexport async function f() {}\nfunction g() {}\nexport { g as \"g.h\" };\nexport class K {}\n",
    )
    .unwrap();
    let imports: Vec<(&str, usize, &Bindings)> = m
        .imports()
        .iter()
        .map(|i| (i.specifier.as_str(), i.line, &i.bindings))
        .collect();
    assert_eq!(
        imports,
        [
            (
                "./x.js",
                1,
                &Bindings::Named(vec![("a".into(), "a".into()), ("b c".into(), "d".into())])
            ),
            ("./y.js", 2, &Bindings::Namespace("ns".into())),
            ("./z.js", 3, &Bindings::None),
            ("./w.js", 4, &Bindings::None),
        ]
    );
    let exports: Vec<(&str, &str, Kind, usize)> = m
        .exports()
        .iter()
        .map(|(n, e)| (n.as_str(), e.local.as_str(), e.kind, e.line))
        .collect();
    assert_eq!(
        exports,
        [
            ("K", "K", Kind::Class, 9),
            ("e", "e", Kind::Const, 5),
            ("f", "f", Kind::AsyncFunction, 6),
            ("g.h", "g", Kind::Function, 8),
        ]
    );
    // The import declarations and the export syntax are blanked, lines
    // kept.
    let lines: Vec<&str> = m.stripped().lines().collect();
    assert_eq!(lines.len(), 9);
    assert!(lines[..4].iter().all(|l| l.trim().is_empty()), "{lines:?}");
    assert_eq!(lines[4], "       const e = 1;");
    assert_eq!(lines[6], "function g() {}");
    assert!(lines[7].trim().is_empty());
}

/// A refusal of a module names its file and line within it, whichever
/// module of the pack it is, and several modules are each refused once.
#[test]
fn each_module_s_refusal_names_its_own_file() {
    let mut files: BTreeMap<String, Vec<u8>> = board();
    files.insert(
        file("rules/wip.js"),
        b"// one\n// two\nimport \"lodash\";\nexport const overLimit = 1;\n".to_vec(),
    );
    files.insert(
        file("docs.js"),
        b"export const allDocs = 1, asCard = 2, live = 3;\nexport default 4;\n".to_vec(),
    );
    let r = check(&files, &Settings::default());
    let got: Vec<(&str, &str, &Place)> = r
        .refusals
        .iter()
        .map(|x| (x.code.as_str(), x.file.as_str(), &x.at))
        .collect();
    assert_eq!(
        got,
        [
            ("library_module", "packs/board/docs.js", &Place::Line(2)),
            ("import_bare", "packs/board/rules/wip.js", &Place::Line(3)),
        ]
    );
}
