// The Worker's door to the checker module (crates/clax-checker): the
// parsing checks of an author's, a model's or a page's JavaScript, built
// as a wasm module of their own. The Worker's module imports `clax_check`
// as `clax-checker` (crates/clax-stack, `apart`); worker_bundle.mjs
// resolves that name to this file and bundles it with the checker's
// wasm-bindgen glue (checker.js), whose module checker_bg.wasm the
// Worker's runtime compiles ahead, as it does index_bg.wasm: an instance
// is made from it synchronously, never compiled from bytes at run time.
//
// A text too deep for the parse overflows the checker's own stack (a
// trap, WebAssembly.RuntimeError) or the runtime's machine stack under it
// (RangeError). Either ends the checker's call only: it is caught here,
// the instance it left half written is dropped, and the next call runs in
// a fresh one (wasm-bindgen's reset, __wbg_reset_state). The Worker's
// module had no parser frame on either stack, and reads the failure as a
// text that could not be checked.

import { __wbg_reset_state, check_body, read_library } from "./checker.js";

const CHECKS = { check_body, read_library };

// Whether the instance must be replaced before it is used again.
let spoiled = false;

/** The answer of the checker's `check` for `text`, as the checker
 * serialised it; a thrown string when there is none. */
export function clax_check(check, text) {
  const run = CHECKS[check];
  if (run === undefined) throw `no check ${check}`;
  if (spoiled) {
    __wbg_reset_state();
    spoiled = false;
  }
  try {
    return run(text);
  } catch (e) {
    spoiled = true;
    const name = e instanceof Error ? e.name : typeof e;
    const message = e instanceof Error ? e.message : String(e);
    throw `${name}: ${message}`;
  }
}
