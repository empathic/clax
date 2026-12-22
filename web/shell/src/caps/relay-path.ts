// The one check of where a relayed call goes (caps/reporter.ts, caps/site.ts).
// The shell makes these calls as the signed-in person, for a page it does not
// trust, so the page's path decides nothing until it is read as the browser
// will send it: `fetch` resolves `..`, `%2e%2e`, a backslash and a tab inside
// the dots, and a check of the text alone would miss them.

/** The address of `path` under `root` (an origin, or an address under one),
 * when the browser would send it exactly as written and `allowed` matches the
 * path after `root`; else null. Callers fetch what this returns, never the
 * page's own string. */
export function relayUrl(root: string, path: string, allowed: RegExp): string | null {
  // An absolute address, and any that could extend `root`'s host.
  if (!path.startsWith("/") || path.includes("#")) return null;
  try {
    const base = new URL(root).href.replace(/\/$/, "");
    const url = new URL(base + path);
    // Resolving changed it: a dot segment in any spelling, a backslash, a
    // control character. No caller sends one: each builds its path from a URL.
    if (url.href !== base + path) return null;
    return allowed.test(path.split("?")[0]) ? url.href : null;
  } catch {
    return null;
  }
}
