//! A library's `clax` (section 8.5): `src/library.d.ts` against the
//! reference's declaration and Clax's own surface.

use crate::{LIBRARY_OPS, library_definition};
use clax_surface::{Author, Limits};

/// Clax's own surface file.
const CLAX: &str = include_str!("../../../clax-bot/src/clax.d.ts");
/// The Pack API reference.
const REFERENCE: &str =
    include_str!("../../../../docs/superpowers/specs/2026-11-30-claxbot-packs/pack-api.md");
/// The library's declaration.
const LIBRARY: &str = include_str!("../library.d.ts");

#[test]
fn the_reads_are_clax_s_own() {
    let clax = clax_surface::parse(CLAX, Author::Clax, &Limits::default()).unwrap();
    // A library's reads take Clax's parameters and answer its results; a
    // library may also fail `invalid` (a collection or an ID its `needs`
    // or the store refuses), beside every code Clax's own read declares.
    for op in ["db.collections", "db.list", "db.get"] {
        let (mine, theirs) = (
            library_definition().operation(op).unwrap().op,
            clax.operation(op).unwrap().op,
        );
        assert_eq!(
            (&mine.name, &mine.params, &mine.result, mine.access),
            (&theirs.name, &theirs.params, &theirs.result, theirs.access),
            "{op}"
        );
        for code in &theirs.throws {
            assert!(mine.throws.contains(code), "{op}: {code}");
        }
    }
    // A library's query pages through every match, so it may fail
    // too_large and says so; its parameters and result are Clax's.
    let (mine, theirs) = (
        library_definition().operation("db.query").unwrap().op,
        clax.operation("db.query").unwrap().op,
    );
    assert_eq!(
        (&mine.params, &mine.result, mine.access),
        (&theirs.params, &theirs.result, theirs.access)
    );
    assert_eq!(mine.throws, ["forbidden", "invalid", "too_large"]);
}

#[test]
fn the_declaration_is_the_reference_s_without_clax_error() {
    let start = REFERENCE.find("### 8.5").expect("section 8.5");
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
