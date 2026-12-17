// Where in a pack's files a library's error was thrown: the page module the
// site serves (`lib.mjs`, the Pack API reference, 5.5 and 6.1) holds every
// module of the pack's library, and the descriptor's `modules` says which
// of its lines came from which file. Pure, so a stack of any browser can be
// read in a test.

/** One module of a pack's library in the served module: its path from the
 * pack's directory, the served line that is its line 1, and its line count
 * (its line `k` is served line `line + k - 1`). */
export type ModuleLines = { path: string; line: number; lines: number };

/** The file of the pack and its line that served line `served` came from,
 * or null for a line no module of `modules` holds (one the site wrote). */
export function sourceLine(served: number, modules: readonly ModuleLines[]): { path: string; line: number } | null {
  for (const m of modules) {
    if (served >= m.line && served < m.line + m.lines) return { path: m.path, line: served - m.line + 1 };
  }
  return null;
}

/** The file and line of the pack where `stack` (an `Error`'s, in any
 * browser's form: Chrome's `at f (url:12:5)`, Firefox's and Safari's
 * `f@url:12:5`) says the error was thrown in the module imported from
 * `url`: its first frame in that module, mapped through `modules`. Null
 * when no frame names a line of that module, or the line is none of a
 * pack's file. */
export function lineOf(stack: unknown, url: string, modules: readonly ModuleLines[]): { path: string; line: number } | null {
  if (typeof stack !== "string" || url === "") return null;
  const at = `${url}:`;
  for (let i = stack.indexOf(at); i >= 0; i = stack.indexOf(at, i + 1)) {
    const m = /^(\d+):\d+/.exec(stack.slice(i + at.length));
    if (m) return sourceLine(Number(m[1]), modules);
  }
  return null;
}
