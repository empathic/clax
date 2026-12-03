//! The hosted Worker's parsing checks, as a wasm module of their own.
//!
//! oxc's parser recurses once for each level of nesting in a text, with
//! no bound of its own. On wasm32 that recursion runs on the module's own
//! stack and on the runtime's machine stack, neither of which the module
//! can size from the text, and an overflow of either ends the module's
//! call with its state half written. The Worker therefore never parses an
//! author's, a model's or a page's JavaScript in its own module: the
//! checks below are built into this one, which the Worker's glue
//! (bazel/wasm/checker_glue.mjs) runs in an instance of its own, dropping
//! the instance after a call that did not end. Each export takes the text
//! and answers the check's answer as JSON, which the caller reads back
//! (`clax_bot_sandbox::body_answer_from_json`,
//! `clax_pack::library_answer_from_json`). It keeps nothing between calls.

use wasm_bindgen::prelude::wasm_bindgen;

/// `clax_bot_sandbox::check_body`'s answer for `code`, as JSON.
#[wasm_bindgen]
#[must_use]
pub fn check_body(code: &str) -> String {
    clax_bot_sandbox::check_body_json(code)
}

/// `clax_pack::read_library`'s answer for `text` (a pack's `lib.js`), as
/// JSON.
#[wasm_bindgen]
#[must_use]
pub fn read_library(text: &str) -> String {
    clax_pack::read_library_json(text)
}
