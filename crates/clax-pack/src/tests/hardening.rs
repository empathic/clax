//! The bound on how deep `lib.js` nests, `clax.json` read as a publish
//! reads it, the line separators, a case's documents held to the store's
//! check, the names of entries, and refusals of a pack for a pack it
//! depends on.

use super::example::TASKS_SURFACE;
use super::refusals::{bytes, file, row, row_under, run, set, settings, want};
use super::{board, check, manifest_with, pointer, replaced, report};
use crate::library::read_library_here;
use crate::{Place, Settings, read_library};

/// What `read_library` answers on a stack no test text comes near.
fn on_a_huge_stack(text: &str) -> Result<crate::Library, crate::Fail> {
    let text = text.to_string();
    std::thread::Builder::new()
        .stack_size(1 << 33)
        .spawn(move || read_library_here(&text))
        .expect("an 8 GiB stack reserved")
        .join()
        .expect("no panic")
}

/// The answer of a read, as `(code, place)` or the exports.
fn answer(r: Result<crate::Library, crate::Fail>) -> Result<Vec<String>, (String, Place)> {
    r.map(|l| l.exports().keys().cloned().collect())
        .map_err(|f| (f.code.as_str().to_string(), f.at))
}

/// Libraries that overflowed oxc's parser, or a walk of its tree, on a
/// 1 MiB and a 2 MiB stack, and each construct they recurse on, 100,000
/// deep: each is read, or refused as oxc refuses it, as it is on a huge
/// stack. A stack overflow aborts this test's process instead of failing
/// an assertion: that abort is the failure it looks for, and the
/// constants of `clax_stack` are what it tests.
#[test]
fn deep_libraries_are_answered_without_overflowing() {
    let parens = |d: usize| format!("{}1{}", "(".repeat(d), ")".repeat(d));
    let export = "\nexport async function cards() { return []; }\n";
    let mut texts = Vec::new();
    for d in [1_000, 100_000] {
        let p = parens(d);
        texts.push(format!("for(;;{{}}/{p}/1);{export}"));
        texts.push(format!(
            "class A {{ x = function(){{}} / {p} / 1 }}{export}"
        ));
        texts.push(format!("const x = \"\u{2028}\" + {p};{export}"));
    }
    texts.push(format!("const x = f{};{export}", "``".repeat(20_000)));
    texts.push(format!("const x = 1..{}a;{export}", "a.".repeat(20_000)));
    texts.push(format!("{}{{}}{export}", "if (a) {} else ".repeat(2_016)));
    for (open, middle, close) in [
        ("(", "1", ")"),
        ("[", "1", "]"),
        ("{a:", "1", "}"),
        ("!", "1", ""),
        ("typeof ", "1", ""),
        ("await ", "1", ""),
        ("new ", "X", ""),
        ("a=>", "1", ""),
        ("a=>{", "", "}"),
        ("a=", "1", ""),
        ("a?b:", "1", ""),
        ("1**", "1", ""),
        ("1+", "1", ""),
        ("a.", "b", ""),
        ("a?.", "b", ""),
        ("f(", "1", ")"),
        ("`${", "1", "}`"),
        ("(function(){return ", "1", "})"),
        ("class{static x=", "1", "}"),
        ("x=class extends ", "Y", "{}"),
    ] {
        let n = 100_000;
        texts.push(format!(
            "let a, x; const y = {}{middle}{};{export}",
            open.repeat(n),
            close.repeat(n)
        ));
    }
    texts.push(format!("{}{{}}{export}", "if(a){}else ".repeat(100_000)));
    for text in &texts {
        assert_eq!(
            answer(read_library(text)),
            answer(on_a_huge_stack(text)),
            "{}",
            &text[..60.min(text.len())]
        );
    }
}

/// The checker module's answer (`read_library_json`, which the Worker
/// reads back with `library_answer_from_json`) is `read_library`'s: a
/// library with its exports and stripped text, a syntax refusal at its
/// line, a module syntax refusal; and text that is not an answer reads as
/// a `lib.js` that could not be read, `too_large` at `E5`.
#[test]
fn the_checkers_answer_reads_back_as_read_librarys() {
    for text in [
        "async function a() { return 1; }\nexport { a as \"columns.list\" };\nexport async function cards() { return []; }\n",
        "export async function cards() { return (; }\n",
        "import x from \"y\";\nexport async function cards() { return []; }\n",
    ] {
        assert_eq!(
            crate::library::library_answer_from_json(&crate::library::read_library_json(text)),
            read_library(text),
            "{text}"
        );
    }
    let garbage = crate::library::library_answer_from_json("not an answer").unwrap_err();
    assert_eq!(
        (garbage.step, garbage.code, garbage.at),
        (crate::Step::E5, crate::Code::TooLarge, Place::Whole)
    );
}

/// A deterministic stream of numbers: no clock, no randomness of the
/// system's.
struct Seq(u64);

impl Seq {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % below as u64) as usize
    }
}

/// Thousands of libraries built from nesting constructs at random
/// depths, some broken: `read_library` answers each as it does on a huge
/// stack.
#[test]
fn read_library_answers_as_on_a_huge_stack() {
    const UNITS: &[(&str, &str)] = &[
        ("(", ")"),
        ("[", "]"),
        ("{a:", "}"),
        ("!", ""),
        ("-", ""),
        ("typeof ", ""),
        ("await ", ""),
        ("new ", ""),
        ("a=>", ""),
        ("a=>{return ", "}"),
        ("a?b:", ""),
        ("1+", ""),
        ("x.", ""),
        ("f(", ")"),
        ("`${", "}`"),
        ("(function(){return ", "})"),
        ("class{static x=", "}"),
        ("/re/.test(", ")"),
        ("'(' + (", ")"),
    ];
    let mut seq = Seq(0x5eed);
    for _ in 0..2_000 {
        let mut text = String::from("export async function cards() {\n  return ");
        let mut closes = Vec::new();
        for _ in 0..seq.next(4_000) {
            let (open, close) = UNITS[seq.next(UNITS.len())];
            text.push_str(open);
            closes.push(close);
        }
        text.push('1');
        for close in closes.iter().rev() {
            text.push_str(close);
        }
        text.push_str(";\n}\n");
        if seq.next(5) == 0 {
            let at = seq.next(text.len());
            text.truncate(text.floor_char_boundary(at));
        }
        assert_eq!(
            answer(read_library(&text)),
            answer(on_a_huge_stack(&text)),
            "{}",
            &text[..60.min(text.len())]
        );
    }
}

/// Libraries of any length, without semicolons or with long chains, are
/// read: nothing is refused for its shape.
#[test]
fn long_libraries_are_read() {
    let lets: String = (0..300).map(|n| format!("let x{n} = {n}\n")).collect();
    for body in [
        lets,
        format!("const q = db{}\n", ".where(1)".repeat(300)),
        format!("const s = `{}`\n", "${a}".repeat(500)),
        format!("const t = {}a\n", "a + ".repeat(1_000)),
        "let a = 4, b = 2\nconst r = a++ / b // ratio\n".to_string(),
        "const get = 4, set = 2\nconst r = get / set\n".to_string(),
        "for (const m of /a(b)/.exec(\"ab\") || []) {}\n".to_string(),
    ] {
        let text = format!("let a, db, x\n{body}export async function cards() {{ return [] }}\n");
        assert!(read_library(&text).is_ok(), "{text}");
    }
}

#[test]
fn clax_json_is_read_as_a_publish_reads_it() {
    let lenient = r#"{"capabilities":{"db":null},"bot":{"packs":["board"],"zzz":1},"zzz":2}"#;
    let a1 = |text: &'static str| {
        row(
            text,
            vec![set("clax.json", text)],
            vec![want("invalid_field", "clax.json", pointer(""))],
        )
    };
    run(vec![
        a1(lenient),
        a1(r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board"]}, "zzz": 2}"#),
        a1(r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board"], "zzz": 1}}"#),
        a1(r#"{"capabilities": {"db": null}, "bot": {"packs": ["board"]}}"#),
        a1(r#"{"capabilities": 1, "bot": {"packs": ["board"]}}"#),
        a1(r#"{"capabilities": {"db": {"read": ["not an id"]}}, "bot": {"packs": ["board"]}}"#),
        row(
            "{} lists no pack, and a publish refuses it",
            vec![set("clax.json", "{}")],
            vec![
                want("invalid_field", "clax.json", pointer("")),
                want("unlisted_pack", "packs/board", Place::Whole),
            ],
        ),
        row(
            "a bot without packs",
            vec![set(
                "clax.json",
                r#"{"capabilities": {"db": {}}, "bot": {}}"#,
            )],
            vec![
                want("invalid_field", "clax.json", pointer("")),
                want("unlisted_pack", "packs/board", Place::Whole),
            ],
        ),
        row(
            "a key given twice, which Clax's reader takes the last of",
            vec![set(
                "clax.json",
                "{\"capabilities\": {},\n\"capabilities\": {\"db\": {}}, \"bot\": {\"packs\": [\"board\"]}}",
            )],
            vec![want("invalid_json", "clax.json", Place::Line(2))],
        ),
        row(
            "A1: clax.json that is not UTF-8",
            vec![bytes("clax.json", b"{\"bot\": \xff}")],
            vec![want("invalid_json", "clax.json", Place::Line(1))],
        ),
    ]);
}

/// U+2028 and U+2029 end a line in JavaScript: refused in every file.
#[test]
fn line_separators_are_refused_in_every_file() {
    let lib = String::from_utf8(board()[&file("lib.js")].clone()).unwrap();
    run(vec![
        row(
            "a // comment that U+2028 ends, and code after it",
            vec![set(
                &file("lib.js"),
                &format!("{lib}// a note\u{2028}evil();\n"),
            )],
            vec![want(
                "hidden_character",
                file("lib.js"),
                Place::Line(lib.lines().count() + 1),
            )],
        ),
        row(
            "U+2029 in a skill's text",
            vec![set(&file("skills/wip-limits.md"), "a\nb\u{2029}c\n")],
            vec![want(
                "hidden_character",
                file("skills/wip-limits.md"),
                Place::Line(2),
            )],
        ),
        row(
            "U+2028 in an agent's words written inline",
            vec![set(
                &file("agents/groomer.json"),
                &replaced(
                    &file("agents/groomer.json"),
                    "{ \"file\": \"groomer.txt\" }",
                    "\"a\\u2028b\"",
                ),
            )],
            vec![want(
                "hidden_character",
                file("agents/groomer.json"),
                pointer("/words"),
            )],
        ),
    ]);
}

/// A case's seeded and expected documents are held to the store's own
/// check of a body.
#[test]
fn a_case_s_documents_are_what_the_store_takes() {
    let c = file("cases/extra.json");
    let case = |documents: String| {
        format!(
            r#"{{"test": "board.cards", "documents": {{"cards": {{"c1": {documents}}}}}, "expect": {{"result": []}}}}"#
        )
    };
    let deep = format!("{}1{}", "{\"a\":".repeat(32), "}".repeat(32));
    let large = format!("{{\"a\": \"{}\"}}", "x".repeat(256 * 1024));
    run(vec![
        row(
            "a body 33 levels deep",
            vec![set(&c, &case(deep))],
            vec![want(
                "invalid_document",
                c.clone(),
                pointer("/documents/cards/c1"),
            )],
        ),
        row(
            "a body over 256 KiB as JSON",
            vec![set(&c, &case(large))],
            vec![want(
                "invalid_document",
                c.clone(),
                pointer("/documents/cards/c1"),
            )],
        ),
        row(
            "a delete marker in a body",
            vec![set(&c, &case(r#"{"a": {"__delete__": true}}"#.into()))],
            vec![want(
                "invalid_document",
                c.clone(),
                pointer("/documents/cards/c1"),
            )],
        ),
        row(
            "a body 32 levels deep is taken",
            vec![set(
                &c,
                &case(format!("{}1{}", "{\"a\":".repeat(31), "}".repeat(31))),
            )],
            vec![],
        ),
    ]);
}

/// A skill's, an agent's or a case's name is at most 59 bytes, so that
/// its file is one segment of at most 64.
#[test]
fn an_entry_s_name_fits_its_file_in_one_segment() {
    let name = |n: usize| "a".repeat(n);
    let skill = String::from_utf8(board()[&file("skills/wip-limits.json")].clone()).unwrap();
    run(vec![
        row(
            "59 bytes",
            vec![set(&file(&format!("skills/{}.json", name(59))), &skill)],
            vec![],
        ),
        row(
            "60 bytes",
            vec![set(&file(&format!("skills/{}.json", name(60))), &skill)],
            vec![want(
                "invalid_name",
                file(&format!("skills/{}.json", name(60))),
                Place::Whole,
            )],
        ),
        row(
            "64 bytes, the longest segment with its suffix past it",
            vec![set(&file(&format!("cases/{}.json", name(64))), "{}")],
            vec![want(
                "invalid_name",
                file(&format!("cases/{}.json", name(64))),
                Place::Whole,
            )],
        ),
    ]);
}

#[test]
fn files_over_their_size() {
    run(vec![
        row_under(
            "B4: surface.d.ts",
            settings(|s| s.surface_bytes = 10),
            vec![],
            vec![want("too_large", file("surface.d.ts"), Place::Whole)],
        ),
        row_under(
            "B4: a text file under agents/",
            settings(|s| s.words_bytes = 10),
            vec![],
            vec![want("too_large", file("agents/groomer.txt"), Place::Whole)],
        ),
    ]);
}

/// A pack refused only for a pack it depends on says so, naming it.
#[test]
fn a_pack_is_refused_for_a_refused_dependency() {
    let edits = vec![
        set(
            "clax.json",
            r#"{"capabilities": {"db": {}}, "bot": {"packs": ["board", "tasks"]}}"#,
        ),
        set("packs/tasks/pack.json", r#"{"clax_pack": "1.0"}"#),
        set(
            "packs/tasks/surface.d.ts",
            &TASKS_SURFACE.replace("declare const tasks", "declare const task"),
        ),
        set(
            "packs/tasks/lib.js",
            "export async function move(id) {\n  return id;\n}\n",
        ),
        set(
            &file("pack.json"),
            &manifest_with(
                "\"needs\": {\n",
                "\"needs\": {\n    \"packs\": {\"tasks\": [\"move\"]},\n",
            ),
        ),
    ];
    run(vec![row(
        "C17: the pack depended on is refused",
        edits,
        vec![
            want(
                "dependency_refused",
                file("pack.json"),
                pointer("/needs/packs/tasks"),
            ),
            want("name_mismatch", "packs/tasks/surface.d.ts", Place::Whole),
        ],
    )]);
}

#[test]
fn messages_name_things_as_a_pack_writes_them() {
    let r = report(&[(
        &file("pack.json"),
        Some(&manifest_with("\"1.0\"", "\"2.0\"")),
    )]);
    assert!(
        r.refusals[0]
            .message
            .ends_with("this Clax speaks 1.0 to 1.1"),
        "{}",
        r.refusals[0].message
    );
    let args = replaced(
        &file("cases/move-archived.json"),
        "[\"c1\", \"Doing\"]",
        "[\"c1\"]",
    );
    let r = report(&[(&file("cases/move-archived.json"), Some(&args))]);
    assert!(
        r.refusals[0].message.starts_with("board.move: "),
        "{}",
        r.refusals[0].message
    );
    // A pointer is never cut short.
    let key = "k".repeat(100);
    let skill = replaced(
        &file("skills/wip-limits.json"),
        "\"description\"",
        &format!("\"{key}\": 1, \"description\""),
    );
    let r = report(&[(&file("skills/wip-limits.json"), Some(&skill))]);
    assert_eq!(r.refusals[0].at, pointer(&format!("/{key}")));
    let r = check(&board(), &Settings::default());
    assert!(r.ok());
}

/// A pack's name is its surface's: the core's bound of a name in
/// `bot.packs`, which cannot name the surface crate, is held to the
/// surface crate's bound of a name.
#[test]
fn a_pack_name_is_bounded_as_a_surface_name_is() {
    assert_eq!(
        clax_core::manifest::MAX_PACK_NAME_BYTES,
        clax_surface::Limits::default().name_bytes
    );
}
