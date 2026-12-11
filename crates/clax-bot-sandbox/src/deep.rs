//! [`check_body`] on code nested as deep as it goes: it answers what
//! oxc answers, and never overflows. A stack overflow aborts the test
//! process instead of failing an assertion: that abort is the failure
//! these tests look for, and the constants of `clax_stack` are what they
//! test.

use super::{BodyError, check_body, check_body_here};

/// What [`check_body_here`] answers on a stack no test text comes near:
/// oxc's own answer.
fn on_a_huge_stack(code: &str) -> Result<(), BodyError> {
    let code = code.to_string();
    std::thread::Builder::new()
        .stack_size(1 << 33)
        .spawn(move || check_body_here(&code))
        .expect("an 8 GiB stack reserved")
        .join()
        .expect("no panic")
}

/// `d` nested parentheses around `1`.
fn parens(d: usize) -> String {
    format!("{}1{}", "(".repeat(d), ")".repeat(d))
}

/// Code that overflowed oxc on a 1 MiB and a 2 MiB stack, and each
/// construct the parser recurses on, 100,000 deep: each is answered,
/// parsed or refused as oxc refuses it.
#[test]
fn deep_code_is_answered_without_overflowing() {
    let mut texts = Vec::new();
    for d in [1_000, 100_000] {
        let p = parens(d);
        texts.push(format!("for(;;{{}}/{p}/1);"));
        texts.push(format!("class A {{ x = function(){{}} / {p} / 1 }}"));
        texts.push(format!("x = \"\u{2028}\" + {p};"));
        texts.push(format!("return {p};"));
    }
    texts.push(format!("x = f{}", "``".repeat(20_000)));
    texts.push(format!("x = 1..{}a", "a.".repeat(20_000)));
    texts.push(format!("{}{{}}", "if (a) {} else ".repeat(2_016)));
    let n = 100_000;
    for (open, middle, close) in [
        ("(", "1", ")"),
        ("[", "1", "]"),
        ("{a:", "1", "}"),
        ("{", "", "}"),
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
        ("f(", "1", ")"),
        ("`${", "1", "}`"),
        ("if(a){}else ", "{}", ""),
        ("l:", ";", ""),
        ("function f(){", "", "}"),
        ("(function(){return ", "1", "})"),
        ("class{static x=", "1", "}"),
        ("x=class extends ", "Y", "{}"),
    ] {
        texts.push(format!(
            "x = {}{middle}{};",
            open.repeat(n),
            close.repeat(n)
        ));
    }
    for text in &texts {
        assert_eq!(
            check_body(text),
            on_a_huge_stack(text),
            "{}",
            &text[..60.min(text.len())]
        );
    }
}

/// Scripts as models write them, which a guess at their depth refused:
/// each is taken.
#[test]
fn scripts_of_any_length_are_taken() {
    let fetches: String = (0..40)
        .map(|n| format!("const page{n} = await clax.web.fetch(\"https://example.com/{n}\")\n"))
        .collect();
    let lets: String = (0..200).map(|n| format!("let x{n} = {n}\n")).collect();
    let chain = format!("const q = db{}", ".where(1)".repeat(200));
    let template = format!("const s = `{}`", "${a}".repeat(500));
    let sum = format!("const t = {}a", "a + ".repeat(1_000));
    for code in [
        fetches.as_str(),
        lets.as_str(),
        chain.as_str(),
        template.as_str(),
        sum.as_str(),
        "let a = 4, b = 2; const r = a++ / b; // ratio\nreturn r;",
        "for (const m of /a(b)/.exec(\"ab\") || []) { console.log(m); }",
        "const r = await /a(b)/.exec(\"ab\"); return r;",
        "function* g() { yield /a(b)/; }\nreturn [...g()];",
        "const get = 4, set = 2; const r = get / set; // ratio\nreturn r;",
        "let html = \"\"; const target = 4; html += \"<td>\" + (target / 2) + \"</td>\"; return html;",
    ] {
        assert_eq!(check_body(code), Ok(()), "{code}");
    }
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

/// Thousands of scripts built from nesting constructs at random depths,
/// some broken: [`check_body`] answers each as oxc does on a huge stack.
#[test]
fn check_body_answers_as_oxc_does_on_a_huge_stack() {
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
        ("<!-- c\n(", ")"),
    ];
    let mut seq = Seq(0x5eed);
    for _ in 0..3_000 {
        let mut opens = String::new();
        let mut closes = Vec::new();
        let depth = seq.next(4_000);
        for _ in 0..depth {
            let (open, close) = UNITS[seq.next(UNITS.len())];
            opens.push_str(open);
            closes.push(close);
        }
        let mut code = format!("return {opens}1");
        for close in closes.iter().rev() {
            code.push_str(close);
        }
        code.push(';');
        if seq.next(5) == 0 {
            // Broken: cut somewhere.
            let at = seq.next(code.len());
            code.truncate(code.floor_char_boundary(at));
        }
        assert_eq!(
            check_body(&code),
            on_a_huge_stack(&code),
            "{}",
            &code[..60.min(code.len())]
        );
    }
}

/// The stack a body check may need is the source's it parses: the
/// wrapper's bytes charged, with one floor.
#[test]
fn a_body_is_charged_as_the_source_it_parses() {
    for code in ["", "return 1", "x = `${(a)}`"] {
        assert_eq!(
            super::body_stack(code),
            clax_stack::javascript(&super::wrap(code))
        );
    }
}

/// The checker module's answer (`check_body_json`, which the Worker reads
/// back with `body_answer_from_json`) is `check_body`'s: taken, refused
/// with its line, refused for a module's use; and text that is not an
/// answer reads as code that could not be checked.
#[test]
fn the_checkers_answer_reads_back_as_check_bodys() {
    for code in [
        "return 1",
        "return (",
        "const a = 1;\nconst b = import(\"x\");",
        "}); (async function () {",
    ] {
        assert_eq!(
            super::body_answer_from_json(&super::check_body_json(code)),
            check_body(code),
            "{code}"
        );
    }
    let garbage = super::body_answer_from_json("not an answer").unwrap_err();
    assert_eq!(garbage.kind, super::ErrorKind::Unavailable);
    assert!(
        garbage
            .message
            .starts_with("the script could not be checked: ")
    );
}
