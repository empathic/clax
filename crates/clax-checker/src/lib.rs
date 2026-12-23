//! The hosted Worker's parsing checks, as a wasm module of their own.
//!
//! oxc's parser recurses once for each level of nesting in a text, with
//! no bound of its own. On wasm32 that recursion runs on the module's own
//! stack and on the runtime's machine stack, neither of which the module
//! can size from the text, and an overflow of either ends the module's
//! call with its state half written. The Worker therefore never parses a
//! pack's module in its own module: the check below is built into this
//! one, which the Worker's glue (bazel/wasm/checker_glue.mjs) runs in an
//! instance of its own, dropping the instance after a call that did not
//! end. The export takes the text and answers the check's answer as JSON,
//! which the caller reads back (`clax_pack::module_answer_from_json`). It
//! keeps nothing between calls.

use wasm_bindgen::prelude::wasm_bindgen;

/// `clax_pack::read_module`'s answer for `text` (a module of a pack), as
/// JSON.
#[wasm_bindgen]
#[must_use]
pub fn read_module(text: &str) -> String {
    clax_pack::read_module_json(text)
}
