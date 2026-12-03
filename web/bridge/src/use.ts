// window.claude.use(name) (claude.d.ts): a memoised promise per name that
// resolves the capability's frozen namespace or null, never during the page's
// first synchronous run, and never rejects. What a name resolves is
// `resolve`'s (bridge.ts: the `origin` part's `originUse` for the page's
// own origin's capabilities, the `caps` part's `resolveUse` for the
// shell's); a part that cannot load resolves null, as a refused capability does.
// window.claude.pack(name) (clax-extensions.d.ts) is memoised the same way.
import { ALIASES } from "./capabilities";

/** A memoised, never-rejecting, later-microtask lookup by the key `keyOf` gives. */
function memoised(resolve: (key: string) => unknown, keyOf: (name: unknown) => string): (name: string) => Promise<unknown> {
  const promises = new Map<string, Promise<unknown>>();
  return function lookup(name: string): Promise<unknown> {
    const key = keyOf(name);
    const cached = promises.get(key);
    if (cached) return cached;
    const p = (async () => {
      await Promise.resolve();
      return resolve(key);
    })().catch(() => null);
    promises.set(key, p);
    return p;
  };
}

export function makeUse(resolve: (name: string) => unknown): (name: string) => Promise<unknown> {
  return memoised(resolve, name => typeof name !== "string" ? "" : Object.prototype.hasOwnProperty.call(ALIASES, name) ? ALIASES[name] : name);
}

/** `claude.pack`: one promise per pack name, as `use` keeps one per capability. */
export function makePack(resolve: (name: string) => unknown): (name: string) => Promise<unknown> {
  return memoised(resolve, name => typeof name === "string" ? name : "");
}
