// window.clax (web/contract/clax/1.1/clax.d.ts): one frozen namespace per
// capability the bridge serves (`NAMESPACES`), built once and present from
// the page's first synchronous run. A namespace does nothing until a member
// is called or `available` is read. `available` then memoises what
// `resolve(name)` grants (bridge.ts: the `origin` part's `originUse` for the
// page's own origin's capabilities, the `caps` part's `resolveUse` for the
// shell's), never in the first synchronous run and never rejecting: the
// capability is available when it is granted at a major the bridge serves,
// and `version` is then the grant's. A change the host reports (`change`:
// an approval landing, a revocation) replaces that promise, so `available`
// read after it answers for the new state; a promise read before it keeps
// its answer. `onAvailable` hears each change of the answer, an approval
// once the new grant resolves.
//
// Once available, every member is the granted namespace's own. Before
// that, an asynchronous member waits for the answer and then calls the
// granted namespace's member, or rejects a HostError `not_granted`. A
// synchronous member (`SYNC_MEMBERS`) answers at once: a builder with a
// handle that keeps its calls and replays them on the granted namespace
// when one of its own members is called, a subscription with its
// unsubscribe, attaching once the capability is available (where it is
// not, its error callback, if it has one, hears `not_granted`), and a value
// reader with `BEFORE`'s value. The page-facing namespace carries every
// served major's members; one the granted major lacks fails
// `not_in_version`.
import { newId } from "./doc-id";
import { BEFORE, CALLABLE, NAMESPACES, type NamespaceShape, type Namespaces, SUBSCRIPTIONS } from "./namespaces";
import { CapabilityError } from "./rpc";

/** What `resolve` grants a capability: its namespace, at the version in force, or null. */
export type Grant = { ns: unknown; version: string } | null;
/** `clax.pack(name)` (web/contract/clax/1.1/clax.d.ts): a pack of this
 * clax's, as the page's version carries it, or null. */
export type PackOf = (name: unknown) => Promise<unknown>;
/** The `clax` global: the root contract, `assetUrl`, `pack`, and each capability's namespace by name. */
export type Clax = Readonly<{ contract: string; assetUrl(id: unknown): string; pack: PackOf } & Record<string, unknown>>;

type Fn = (...args: unknown[]) => unknown;
type Step = readonly [member: string, args: unknown[]];

/** The URL of this artifact's asset `id` on its own site, where `assets`
 * serves it: an asset is served only on the site of the artifact that
 * holds it, so a page loads only its own. */
export const assetUrl = (id: unknown): string => `${location.origin}/_clax/blob/${encodeURIComponent(String(id))}`;

const majorOf = (version: string) => (/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(version) ? Number(version.split(".")[0]) : -1);

/** The function that hears a subscription's failure: its second function
 * argument (`onSnapshot(next, error)`, `room.on(topic, handler, onError)`),
 * else its options' `onError` (`location.watch(onUpdate, {onError})`). */
function onErrorOf(args: unknown[]): Fn | null {
  const fns = args.filter((a): a is Fn => typeof a === "function");
  if (fns.length > 1) return fns[1];
  const last = args[args.length - 1];
  const f = last && typeof last === "object" ? (last as { onError?: unknown }).onError : undefined;
  return typeof f === "function" ? (f as Fn) : null;
}

// Each HostError `hostError` made, to the plain object it was made from.
const plain = new WeakMap<object, object>();

/** A rejection of capability `ns` as a HostError: a plain `{code, message,
 * …}` (what `sample` rejects with) becomes one with the same fields,
 * retryable as `ns`'s contract says; anything else is kept. */
function hostError(e: unknown, ns: string): unknown {
  if (!e || typeof e !== "object" || e instanceof Error || typeof (e as { code?: unknown }).code !== "string") return e;
  const { code, message, ...extra } = e as { code: string; message?: unknown };
  const made = new CapabilityError(code, String(message ?? ""), extra, ns);
  plain.set(made, e);
  return made;
}

/** The plain object a namespace's member rejected with, where window.clax
 * made a HostError of it (`hostError`); any other `e` itself. */
export const plainOf = (e: unknown): unknown => (e && typeof e === "object" && plain.get(e)) || e;

/** Member `m` of `target` (the call itself when `m` is ""), a member of
 * capability `ns`, or `missing()` thrown when it has none; a promise it
 * returns rejects a HostError. */
function callOn(target: unknown, m: string, args: unknown[], missing: (m: string) => CapabilityError, ns: string): unknown {
  const f = m === "" ? target : target == null ? undefined : (target as Record<string, unknown>)[m];
  if (typeof f !== "function") throw missing(m);
  const r = (f as Fn).apply(target, args);
  return r instanceof Promise ? r.catch(e => { throw hostError(e, ns); }) : r;
}

/** `db` 1.x's references carry their path, and a document's its ID, before
 * `db` is available: the path `steps` build (none for a query). */
function dbPath(steps: readonly Step[]): string | undefined {
  let path = "";
  for (const [m, [a]] of steps) {
    if (m === "doc" || m === "collection") path = path ? `${path}/${String(a)}` : String(a);
    else if (m === "artifact") path = "";
    else return undefined;
  }
  return path || undefined;
}

function capability(name: string, shapes: Readonly<Record<number, NamespaceShape>>, resolve: (name: string) => Grant | Promise<Grant>) {
  const majors = Object.values(shapes);
  const members = [...new Set(majors.flatMap(s => s.members))];
  const sync = new Set(majors.flatMap(s => s.sync));
  const listeners = new Set<(available: boolean) => void>();
  // The grant: undefined while unknown, null where unavailable.
  let grant: { ns: unknown; version: string } | null | undefined;
  let version: string | null = null;
  let asked: Promise<boolean> | null = null;

  const refuse = () => new CapabilityError("not_granted", `${name} is not available to this view`);
  const missing = (m: string) => new CapabilityError("not_in_version", `${name} ${version} has no ${m || "call"}`);

  function ask(): Promise<boolean> {
    if (asked) return asked;
    const q: Promise<boolean> = (async () => { await Promise.resolve(); return resolve(name); })()
      .then(g => (g && typeof g.version === "string" && Object.hasOwn(shapes, majorOf(g.version)) ? g : null), () => null)
      .then(g => {
        // A change reported while this was out asked again.
        if (asked !== q) return asked ?? false;
        grant = g;
        version = g ? g.version : null;
        return g !== null;
      });
    return (asked = q);
  }

  const emit = (available: boolean) => {
    for (const cb of [...listeners]) {
      try { cb(available); } catch (e) { reportError(e); }
    }
  };

  /** A change of availability the host reported: a revocation refuses at
   * once; an approval asks `resolve` again, unless nothing has asked yet and
   * nothing listens (the namespace stays idle until it is used). */
  function change(available: boolean): void {
    const before = grant === undefined ? undefined : grant !== null;
    if (!available) {
      grant = null;
      version = null;
      asked = Promise.resolve(false);
      if (before !== false) emit(false);
      return;
    }
    const idle = asked === null && !listeners.size;
    grant = undefined;
    asked = null;
    if (!idle) void ask().then(now => { if (now !== before) emit(now); });
  }

  const kindOf = (m: string) => (!sync.has(m) ? "async" : SUBSCRIPTIONS.has(m) ? "subscription" : Object.hasOwn(BEFORE, m) ? "value" : "builder");

  /** Member `m`, called with `args`, of the handle `at` reaches (the
   * namespace itself for `steps` []), while the grant is unknown or refused
   * or the granted major lacks what `steps` and `m` name. */
  function later(at: () => unknown, steps: readonly Step[], m: string, args: unknown[]): unknown {
    switch (kindOf(m)) {
      case "async":
        return ask().then(() => callOn(at(), m, args, missing, name));
      case "subscription": {
        let off: unknown;
        let dead = false;
        void ask().then(() => {
          if (dead) return;
          try {
            off = callOn(at(), m, args, missing, name);
          } catch (e) {
            const cb = onErrorOf(args);
            if (cb) { try { cb(e); } catch (x) { reportError(x); } } else if (!(e instanceof CapabilityError && e.code === "not_granted")) reportError(e);
          }
        });
        return () => { dead = true; if (typeof off === "function") off(); };
      }
      case "value":
        void ask();
        return BEFORE[m];
      default:
        void ask();
        // A new document's ID is fixed now, so the reference keeps it once replayed.
        return handle([...steps, [m, name === "db" && m === "doc" && steps.length > 0 && args[0] === undefined ? [newId(), ...args.slice(1)] : args]]);
    }
  }

  /** Member `m` of the handle `at` reaches: the granted namespace's own
   * when it is granted and has it, else answered as `later` does. */
  function call(at: () => unknown, steps: readonly Step[], m: string, args: unknown[]): unknown {
    if (grant) {
      let target: unknown;
      try { target = at(); } catch { target = undefined; }
      const f = target == null ? undefined : m === "" ? target : (target as Record<string, unknown>)[m];
      if (typeof f === "function") return callOn(target, m, args, missing, name);
    }
    return later(at, steps, m, args);
  }

  /** The handle a builder returned before the capability was available:
   * `steps` replayed on the granted namespace once, kept for that grant. */
  function handle(steps: readonly Step[]): object {
    let kept: { ns: unknown; at: unknown } | null = null;
    const at = (): unknown => {
      if (!grant) throw refuse();
      const ns = grant.ns;
      if (!kept || kept.ns !== ns) kept = { ns, at: steps.reduce<unknown>((h, [s, a]) => callOn(h, s, a, missing, name), ns) };
      return kept.at;
    };
    return new Proxy(Object.freeze({}), {
      get(_, p) {
        if (typeof p !== "string") return undefined;
        if (grant) {
          let target: unknown;
          try { target = at(); } catch { target = undefined; }
          const v = target == null ? undefined : (target as Record<string, unknown>)[p];
          if (typeof v === "function") return (...args: unknown[]) => callOn(target, p, args, missing, name);
          if (v !== undefined) return v;
        }
        // No thenable: awaiting a handle gives the handle.
        if (p === "then") return undefined;
        if (name === "db" && (p === "path" || p === "id")) {
          const path = dbPath(steps);
          return p === "path" ? path : steps[steps.length - 1][0] === "doc" && path ? path.slice(path.lastIndexOf("/") + 1) : undefined;
        }
        return (...args: unknown[]) => later(at, steps, p, args);
      },
    });
  }

  const root = () => {
    if (!grant) throw refuse();
    return grant.ns;
  };
  const top = (m: string) => (...args: unknown[]) => call(root, [], m, args);
  const ns: object = CALLABLE.has(name) ? top("") : {};
  for (const m of members) Object.defineProperty(ns, m, { value: top(m), enumerable: true });
  // Not enumerated: a namespace's keys are its contract's members, the ones
  // the polyfill's use() (polyfill-claude.ts) always resolved.
  Object.defineProperties(ns, {
    available: { get: ask },
    version: { get: () => version },
    onAvailable: {
      value: (cb: unknown) => {
        if (typeof cb !== "function") throw new TypeError(`${name}.onAvailable takes a function`);
        const f = cb as (available: boolean) => void;
        listeners.add(f);
        return () => { listeners.delete(f); };
      },
    },
  });
  return { ns: Object.freeze(ns), change };
}

/** `clax.pack` over `resolve`, which finds a pack by its name (bridge.ts:
 * the `pack` part over the `origin` part's site client): one promise per
 * name, settling no sooner than a later microtask and never rejecting; a
 * name that is no string is looked up as "", which no pack has. */
export function makePack(resolve: (name: string) => unknown): PackOf {
  const promises = new Map<string, Promise<unknown>>();
  return (name: unknown) => {
    const key = typeof name === "string" ? name : "";
    let p = promises.get(key);
    if (!p) {
      p = (async () => {
        await Promise.resolve();
        return (await resolve(key)) ?? null;
      })().catch(() => null);
      promises.set(key, p);
    }
    return p;
  };
}

/** The `clax` global for a page served under root `contract`: each
 * capability's namespace at the majors `namespaces` serves, granted by
 * `resolve`; `onChange` registers the listener that hears the host report a
 * change of a capability's availability; `pack` is `clax.pack` (root
 * 1.1). The root's members are the latest served minor's whatever minor
 * the page declares, as minors only add. */
export function makeClax(
  resolve: (name: string) => Grant | Promise<Grant>,
  onChange: (listener: (name: string, available: boolean) => void) => void,
  contract: string,
  namespaces: Namespaces = NAMESPACES,
  pack: PackOf = makePack(() => null),
): Clax {
  const caps = new Map(Object.entries(namespaces).map(([name, shapes]) => [name, capability(name, shapes, resolve)]));
  onChange((name, available) => caps.get(name)?.change(available));
  return Object.freeze({ contract, assetUrl, pack, ...Object.fromEntries([...caps].map(([name, c]) => [name, c.ns])) }) as Clax;
}

/** Defines `clax` on `target` (the page's window), read-only and
 * enumerable (a legacy page's `claude` is polyfill-claude.ts's). `clax`
 * stays configurable: a page's own top-level `clax` binding in a classic
 * script (`const clax = Clax.overlay(…)`, or a `function clax`) shadows or
 * replaces it instead of failing with "Identifier 'clax' has already been
 * declared", which a non-configurable global would cause; a `var clax = …`
 * keeps the bridge's. A `clax` the page already defined non-configurable
 * stays the page's, with a warning. */
export function installGlobals(target: object, clax: Clax): void {
  try {
    Object.defineProperty(target, "clax", { value: clax, writable: false, configurable: true, enumerable: true });
  } catch (e) {
    console.warn("clax: could not install window.clax", e);
  }
}
