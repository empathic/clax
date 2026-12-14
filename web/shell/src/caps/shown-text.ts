// How the shell shows text it did not write and must not trust (a stored
// file's contents and name, a document's path and data): as text, with each
// character that reorders or hides text shown by its code point.

// Characters that reorder or hide text where they stand (bidirectional
// controls, zero-width marks): an author could use them to make what is
// shown read otherwise than it is.
const HIDDEN = /[​-‏‪-‮⁠-⁤⁦-⁩﻿]/g;

/** `text` with each character that reorders or hides text shown as its code point (`⟨U+202E⟩`). */
export function shownText(text: string): string {
  return text.replace(HIDDEN, c => `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`);
}
