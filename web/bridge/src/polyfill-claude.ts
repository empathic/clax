// window.claude (web/contract/0.3.0/claude.d.ts) on a page whose bridge tag
// names no `clax@` root: `use(name)` over the bridge's own window.clax
// (clax.ts), never the page's, so a page that defined a `clax` of its own
// keeps a working window.claude. `use(name)` resolves the capability's
// window.clax namespace when its `available` resolves true, else null; it
// never resolves during the page's first synchronous run and never
// rejects. One promise is kept per capability (`self` and `artifact` share
// one) while the capability's `available` stays the same promise (a change
// of availability, an approval or a revocation while the page is open,
// replaces it, so a `use` after the change answers for the new state), and
// one per other name. A legacy page's capabilities are each granted at 1.0, which
// serves 0.3.0's shape; `TRANSLATE` holds what differs.
import { type Clax, plainOf } from "./clax";
import { CapabilityError, isCapabilityError } from "./rpc";

/** A window.clax namespace's own members (web/contract/clax/1.0/clax.d.ts `Capability`). */
type Capability = { readonly available: Promise<boolean>; onAvailable(cb: (available: boolean) => void): () => void };

/** window.claude: `use` resolves the namespace 0.3.0's (and 0.2.61's) `ClaudeCapabilityMap` names, or null. */
export type ClaudePolyfill = Readonly<{ use<T = unknown>(name: string): Promise<T | null>; assetUrl(id: unknown): string }>;

/** Each name whose 0.3.0 meaning is not window.clax's namespace of that
 * name: what `use` checks and resolves instead, a capability (its own
 * `available` and `onAvailable`) or null. `self` is `artifact`; `files` and
 * `mcp` are claude.ai's, which Clax never serves. Where a capability's 1.x
 * departs from 0.3.0, its entry wraps `clax.<cap>` back to 0.3.0's shape,
 * keeping `available` and `onAvailable`: `sample`'s failures are the plain
 * `{code, message, text}` objects 0.3.0 rejects with, where window.clax's
 * are HostErrors; `artifact`'s (and `self`'s) `contract_required`, which
 * 0.3.0's closed union of codes lacks, is its `invalid_content`
 * (`legacyArtifact`). */
export const TRANSLATE: Readonly<Record<string, (clax: Clax) => unknown>> = Object.freeze({
  self: (clax: Clax) => failuresAs(clax.artifact, legacyArtifact),
  artifact: (clax: Clax) => failuresAs(clax.artifact, legacyArtifact),
  files: () => null,
  mcp: () => null,
  sample: (clax: Clax) => failuresAs(clax.sample, plainOf),
});

type Fn = (...args: unknown[]) => unknown;

const isCapability = (v: unknown): v is Capability =>
  (typeof v === "object" || typeof v === "function") && v !== null && typeof (v as Partial<Capability>).onAvailable === "function";

/** `artifact`'s failures as 0.3.0 has them: `contract_required` (a page
 * published before root contracts cannot publish itself, as every new
 * version declares one) is `invalid_content`, one of 0.3.0's codes, with
 * the same message; every other failure is kept. */
export function legacyArtifact(e: unknown): unknown {
  if (!isCapabilityError(e) || e.code !== "contract_required") return e;
  return new CapabilityError("invalid_content", e.message, { retryable: false }, "artifact");
}

const views = new WeakMap<(e: unknown) => unknown, WeakMap<object, object>>();

/** One view of capability `cap`, kept per `cap` and `as`: its members (and
 * the call itself, for a callable namespace) reject with `as` of what
 * window.clax rejected with, with `cap`'s own `available`, `version` and
 * `onAvailable`, not enumerated. */
function failuresAs(cap: unknown, as: (e: unknown) => unknown): object | null {
  if (!isCapability(cap)) return null;
  let kept = views.get(as);
  if (!kept) views.set(as, (kept = new WeakMap()));
  let view = kept.get(cap);
  if (!view) {
    const wrap = (f: Fn): Fn => (...args) => {
      const r = f(...args);
      return r instanceof Promise ? r.catch(e => { throw as(e); }) : r;
    };
    const v: Record<string, unknown> = typeof cap === "function" ? (wrap(cap as unknown as Fn) as unknown as Record<string, unknown>) : {};
    for (const [k, m] of Object.entries(cap)) v[k] = typeof m === "function" ? wrap(m as Fn) : m;
    Object.defineProperties(v, {
      available: { get: () => cap.available },
      version: { get: () => (cap as { version?: unknown }).version },
      onAvailable: { value: (cb: (available: boolean) => void) => cap.onAvailable(cb) },
    });
    kept.set(cap, (view = Object.freeze(v)));
  }
  return view;
}

/** The window.claude object over `clax`. */
export function claudePolyfill(clax: Clax): ClaudePolyfill {
  // Keyed by the capability, else by the name, with the capability's
  // `available` promise it answers for (a change of availability replaces it).
  const kept = new Map<unknown, [unknown, Promise<unknown>]>();
  function use<T>(name: string): Promise<T | null> {
    const key = typeof name === "string" ? name : "";
    const found = Object.hasOwn(TRANSLATE, key) ? TRANSLATE[key](clax) : Object.hasOwn(clax, key) ? clax[key] : null;
    const cap = isCapability(found) ? found : null;
    const available = cap?.available;
    let k = kept.get(cap ?? key);
    if (!k || k[0] !== available) {
      const p = (async () => {
        await Promise.resolve();
        return cap && (await available) ? cap : null;
      })().catch(() => null);
      kept.set(cap ?? key, (k = [available, p]));
    }
    return k[1] as Promise<T | null>;
  }
  return Object.freeze({ use, assetUrl: clax.assetUrl });
}

/** Defines `claude` on `target` (the page's window) as `clax`'s polyfill:
 * read-only, enumerable and non-configurable, as window.claude always was.
 * A `claude` the page already defined non-configurable stays the page's,
 * with one warning. */
export function installClaudePolyfill(clax: Clax, target: Window): void {
  try {
    Object.defineProperty(target, "claude", { value: claudePolyfill(clax), writable: false, configurable: false, enumerable: true });
  } catch (e) {
    console.warn("clax: could not install window.claude", e);
  }
}
