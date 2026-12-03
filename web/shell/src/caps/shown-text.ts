// How the shell shows text it did not write and must not trust (a pack's
// files, an agent's name, a run's result, a long-lived state's name): as
// text, with each character that reorders or hides text shown by its code
// point; and a hash named in passing. Kept on its own so ClaxBot's run
// panel and the Inspect page show such text the same way.

// Characters that reorder or hide text where they stand (bidirectional
// controls, zero-width marks): an author could use them to make the code
// shown read otherwise than it runs.
const HIDDEN = /[​-‏‪-‮⁠-⁤⁦-⁩﻿]/g;

/** `text` with each character that reorders or hides text shown as its code point (`⟨U+202E⟩`), so what is shown reads as it runs. */
export function shownText(text: string): string {
  return text.replace(HIDDEN, c => `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`);
}

/** A hash as the screens name it in passing: `sha256:` and its first 12 hex digits. */
export function shortHash(hash: string): string {
  return hash.startsWith("sha256:") ? hash.slice(0, 19) : hash.slice(0, 12);
}
