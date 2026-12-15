//! A library's `clax` (section 6.2): `src/library.d.ts` against the
//! reference's declaration and Clax's own surface.

use super::REFERENCE;
use crate::runtime::{LIBRARY_OPS, library_definition};
use clax_surface::{Author, Limits};

/// Clax's own surface file.
const CLAX: &str = include_str!("../../../clax-bot/src/clax.d.ts");
/// The library's declaration.
const LIBRARY: &str = include_str!("../library.d.ts");

#[test]
fn the_reads_are_clax_s_own() {
    let clax = clax_surface::parse(CLAX, Author::Clax, &Limits::default()).unwrap();
    // Each read takes Clax's parameters and gives its result; a library
    // may fail with each code Clax's read declares, and with more: a
    // query pages through every match, so it may fail too_large.
    for op in ["db.collections", "db.list", "db.get", "db.query"] {
        let (mine, theirs) = (
            library_definition().operation(op).unwrap().op,
            clax.operation(op).unwrap().op,
        );
        assert_eq!(
            (&mine.params, &mine.result, mine.access),
            (&theirs.params, &theirs.result, theirs.access),
            "{op}"
        );
        assert!(
            theirs.throws.iter().all(|c| mine.throws.contains(c)),
            "{op}: {:?} against {:?}",
            mine.throws,
            theirs.throws
        );
    }
    let mine = library_definition().operation("db.query").unwrap().op;
    assert_eq!(mine.throws, ["forbidden", "invalid", "too_large"]);
}

#[test]
fn the_declaration_is_the_reference_s_without_clax_error() {
    let start = REFERENCE.find("### 6.2").expect("section 6.2");
    let block = &REFERENCE[start..];
    let block = &block[block.find("```ts\n").expect("its declaration") + 6..];
    let block = &block[..block.find("```").expect("its end")];
    let reference: Vec<&str> = block
        .lines()
        .filter(|l| !l.contains("error(code: string") && !l.contains("Pack API: an error"))
        .collect();
    let library: Vec<&str> = LIBRARY.lines().filter(|l| !l.starts_with("//")).collect();
    assert_eq!(library, reference);
}

#[test]
fn the_library_ops_are_the_declaration_s() {
    let declared: Vec<&str> = library_definition().operations().map(|o| o.name).collect();
    assert_eq!(declared, LIBRARY_OPS);
}
