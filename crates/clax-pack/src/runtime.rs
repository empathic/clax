//! What a library sees when it runs (Pack API reference, sections 6.2
//! and 6.7): the declaration of its `clax`, which the library runtime
//! checks each of its inner calls' arguments against, and the bounds the
//! runtime holds a call to. The page's runtime (`web/bridge/src/pack/`)
//! repeats them; the conformance fixture (`conformance/page`) holds the
//! two equal.

use clax_surface::{Author, Definition, Limits};
use std::sync::LazyLock;

/// The most inner calls one library call makes, its dependencies' calls
/// included (section 6.7): a script's call limit in Clax's sandbox
/// (`clax_bot_sandbox::Limits::default().max_calls`).
pub const MAX_CALLS: usize = 200;

/// The most bytes of a library call's result, as JSON (section 6.7): a
/// script's result limit in Clax's sandbox
/// (`clax_bot_sandbox::Limits::default().max_result_bytes`).
pub const MAX_RESULT_BYTES: usize = 64 * 1024;

/// The most bytes of one call's arguments, as JSON (section 6.7): a
/// script call's in Clax's sandbox
/// (`clax_bot_sandbox::Limits::default().max_call_args_bytes`).
pub const MAX_CALL_ARGS_BYTES: usize = 256 * 1024;

/// The most bytes of the message a call settles with (section 6.4): a
/// longer one is cut on a character's boundary.
pub const MESSAGE_BYTES: usize = 4 * 1024;

/// The operations of a library's `clax`, by name below it.
pub const LIBRARY_OPS: [&str; 5] = [
    "db.collections",
    "db.list",
    "db.get",
    "db.query",
    "db.batch",
];

/// The declaration of a library's `clax` (`src/library.d.ts`).
const LIBRARY_SURFACE: &str = include_str!("library.d.ts");

static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    clax_surface::parse(LIBRARY_SURFACE, Author::Clax, &Limits::default())
        .unwrap_or_else(|e| panic!("crates/clax-pack/src/library.d.ts: {e}"))
});

/// The declaration of a library's five `db` operations (section 6.2,
/// `src/library.d.ts`), read once under the surface crate's default
/// limits: what an inner call's arguments are checked against.
#[must_use]
pub fn library_definition() -> &'static Definition {
    &DEFINITION
}
