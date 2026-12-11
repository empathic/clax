// One call of a pack's library in the clax's own page (the Pack API
// reference, 8.11), as the server's library runtime makes one for a run
// (crates/clax-pack-run: host.rs, settle.rs), so a library behaves the
// same called by a run and by a person's click:
//
// - The call's arguments are checked against the pack's surface
//   (`invalid_args`), then the library's module (the site's
//   `packs/<name>/lib.mjs`, clax_pack's `page_module`) runs the operation
//   with a `clax` of the call's own: the four reads, `db.batch` and
//   `clax.error`, nothing else. Its top level runs anew each call.
// - Inner calls are made as the sandbox's engine makes them
//   (crates/clax-bot-js): each is counted and its arguments' JSON measured
//   in UTF-8 when the library makes it, then queued; the queue's first is
//   sent only once the library has nothing left to run but what it awaits
//   (a macrotask after its microtasks), one at a time, and whatever is
//   still queued when its body settles is never sent. A body that awaits
//   what never settles, with no call left to send, ends `provider_error`.
// - Each inner call goes through JSON both ways, as the sandbox's prelude
//   sends it, and is checked in the host's order: its arguments against a
//   library's `clax` (`invalid_args`), one write a call (`one_write`),
//   `needs` (`forbidden`), the pins of 8.6 (`invalid`), the store's checks
//   of a batch that need no store, then the site, as the viewer, at the
//   viewer's level under the clax's db rules (pack/docs.ts).
//   A batch is sent without last-writer-wins: an unpinned set creates, and
//   is a `conflict` when the document exists, as in a run.
// - The call settles as 8.8 says: a value the result type takes; the code
//   of a host error the library throws (known by identity, as the
//   sandbox knows its own) when it is `conflict`, `forbidden` or declared;
//   `invalid_result` for anything else it returns or throws with a code;
//   `provider_error` for what is no host error. A request the site did not
//   answer ends the call `unavailable`, retryable, whatever the library
//   does, and `unknown_outcome` once its batch was sent.
//
// What differs from a run (8.11): no sandbox, journal or run; the clock and
// `Math.random` are the browser's; and `needs` and
// one write are checks on the author, not walls; the library shares the
// page's globals (state may outlive a call; `fetch`, `document` and `window`
// exist). The run's limits on CPU, memory and logs are not kept; its limits
// on calls, arguments and the result are. As in a run, the engine's turn
// (`turn`) comes once the library has run what the page queued: a library
// awaiting a promise the page settles in a later task (`fetch`, a timer)
// with no clax call queued or out ends `provider_error`, never waited for.
//
// A dependency (8.10): `clax.<dep>.<op>` for each operation `needs.packs`
// declares is an inner call like the others, answered by the dependency's
// library (loaded from the same version of the clax, `Tree`) run as a
// call of its own one level below, with its own `needs`, engine and one
// write: a call of an operation not tagged `@read` is the caller's one
// write, and a chain is at most `PLACE_LEVELS` deep (the run's journal
// places). The calls of one tree share what a run's tree shares
// (crates/clax-pack-run/src/deps.rs): a batch sent anywhere lands the
// whole tree; while an operation tagged `@read` runs, a batch or a call
// of an operation not tagged `@read`, by it or below it, is `forbidden`;
// a write, or a call of an operation not tagged `@read`, is `forbidden`
// when the pack making it or any above it may not write (9.4, the site's
// `pack_data_changed`), until the tree landed; and its inner calls, at
// every level, count toward the one `MAX_CALLS`.

import { CapabilityError } from "../rpc";
import type { LibraryDocs } from "./docs";
import { LIBRARY } from "./library";
import { type Entry, type Refusal, batchRefusal, collectionOf, covered, outside, pinRefusal } from "./rules";
import { type Manifest, checkArgs, checkResult, operationOf } from "./values";

/** `clax_bot_sandbox::Limits::default()`'s `max_calls`, `max_result_bytes`
 * and `max_call_args_bytes`. */
export const MAX_CALLS = 200;
export const MAX_RESULT_BYTES = 64 << 10;
export const MAX_CALL_ARGS_BYTES = 256 << 10;
/** `clax_pack_run::MESSAGE_BYTES`: the most bytes of a settled message. */
export const MESSAGE_BYTES = 4 << 10;
/** The deepest JSON the sandbox's host reads back: an array or object
 * more deeply nested is no JSON of a call (serde_json's limit of 128). */
export const MAX_JSON_DEPTH = 127;
/** `clax_surface::wire::CORE_CODES`: codes only Clax's core gives. */
export const CORE_CODES = ["call_limit", "cancelled", "effect_limit", "expired", "internal_error", "invalid_args", "invalid_result", "key_reused", "park_limit", "parked_runs_limit", "provider_error", "replay_diverged", "run_not_claimed", "script_finished", "step_mismatch", "unknown_op", "unknown_outcome", "waiting"];
/** `clax_pack_run::PLACE_LEVELS`: the longest chain of libraries a run's
 * journal places (section 8.10). */
export const PLACE_LEVELS = 4;
/** The codes a call settles with that `clax.pack`'s contract calls
 * retryable (web/contract/clax/1.1/clax.d.ts, `PackErrorCode`): the site
 * did not answer and nothing was sent that may have landed (`unavailable`),
 * or a document the call read or wrote changed under its batch
 * (`conflict`). Never `unknown_outcome`: its batch may have landed. */
export const RETRYABLE: readonly string[] = ["unavailable", "conflict"];
/** The error-code grammar of `clax.error` (8.7). */
const CODE = /^[a-z][a-z0-9_]{0,63}$/;

/** A pack as the site describes it (`GET /_clax/api/packs/<name>`). */
export type Descriptor = {
  name: string;
  clax_pack: string;
  hash: string;
  data: number;
  /** Why its library may not write now (9.4: a message starting
   * `pack_data_changed`), null when it may. */
  pack_data_changed: string | null;
  needs: { db: { read: string[]; write: string[] }; packs: Record<string, string[]> };
  surface: Manifest;
  library: string[];
  self_prefixes: string[];
  module: string | null;
};

/** The library's module's default export: one call of `op` on `args`. */
export type Lib = (clax: unknown, op: string, args: unknown[]) => Promise<unknown>;
/** The documents the library's calls reach (pack/docs.ts). */
export type Docs = LibraryDocs;
/** Each inner call that reached the host, in the order of its place (as a
 * run's journal keeps them): its operation, for a refusal its code and a
 * batch entry's index and path, and for a dependency's call below the
 * first level, its place's path (`at`). */
export type Trace = { op: string; code?: string; index?: number; path?: string; at?: number[] }[];
/** A pack a library may call and its module's function, by name: the
 * packs of the same version of the clax. */
export type Tree = ReadonlyMap<string, { d: Descriptor; lib: Lib | null }>;

/** What one tree of calls shares: whether a batch of it was sent, its
 * inner calls sent, at every level, and why it ran out of them. */
type Shared = { landed: boolean; calls: number; exhausted: string | null };
/** Where a library runs in a call tree: the packs it may call, its depth
 * (1 for the one the page called), its place's path, the inner calls
 * recorded, what the tree shares, the packs above it (nearest first), and
 * the operation tagged `@read` running at or above it, if one is. */
type At = { tree: Tree; depth: number; path: number[]; record: [number[], Trace[number]][]; shared: Shared; above: Descriptor[]; read: string | null };

const utf8 = (s: string) => new TextEncoder().encode(s).length;

/** `m` cut to at most `MESSAGE_BYTES` bytes, on a character's boundary. */
export function cut(m: string): string {
  if (utf8(m) <= MESSAGE_BYTES) return m;
  let out = "";
  let n = 0;
  for (const ch of m) {
    n += utf8(ch);
    if (n > MESSAGE_BYTES) break;
    out += ch;
  }
  return out;
}

/** The deepest nesting of arrays and objects in the JSON text `json`. */
export function jsonDepth(json: string): number {
  let depth = 0;
  let most = 0;
  let inString = false;
  for (let i = 0; i < json.length; i++) {
    const c = json[i];
    if (inString) {
      if (c === "\\") i++;
      else if (c === "\"") inString = false;
    } else if (c === "\"") inString = true;
    else if (c === "[" || c === "{") most = Math.max(most, ++depth);
    else if (c === "]" || c === "}") depth--;
  }
  return most;
}

/** `v` through JSON, as the sandbox passes values; `undefined` when it has
 * none a reader takes (a cycle, a BigInt, nesting past `MAX_JSON_DEPTH`) or
 * its JSON is over `maxBytes` bytes of UTF-8, as the engine counts. */
function throughJson(v: unknown, maxBytes = Infinity): { json: string; value: unknown } | undefined {
  let json: string | undefined;
  try {
    json = JSON.stringify(v);
  } catch {
    return undefined;
  }
  if (json === undefined || (maxBytes !== Infinity && utf8(json) > maxBytes) || jsonDepth(json) > MAX_JSON_DEPTH) return undefined;
  return { json, value: JSON.parse(json) };
}

/** Runs `f` once the page has run every job queued now (a macrotask). */
function later(f: () => void): void {
  if (typeof MessageChannel === "function") {
    const c = new MessageChannel();
    c.port1.onmessage = () => { c.port1.close(); f(); };
    c.port2.postMessage(null);
  } else setTimeout(f, 0);
}

/** A failure of the site or the transport (not a refusal): the call stops. */
const isFailure = (e: unknown) => e instanceof Error && (e as { retryable?: unknown }).retryable === true;

/** Runs one call of `op` (its name below the surface) of the pack `d`,
 * whose module's default export is `lib`, on `args`, over the site's
 * `docs`: what it settles as, or a `CapabilityError` (the contract's
 * `HostError`) with its code (and, for a batch entry, `op` and `path`),
 * `retryable` for the codes `RETRYABLE` names.
 * `trace`, when given, gets each inner call that reached the host. */
export async function runCall(d: Descriptor, lib: Lib, docs: Docs, op: string, args: unknown[], trace?: Trace, tree: Tree = new Map()): Promise<unknown> {
  const at: At = { tree, depth: 1, path: [], record: [], shared: { landed: false, calls: 0, exhausted: null }, above: [], read: null };
  try {
    return await runAt(d, lib, docs, op, args, at);
  } finally {
    if (trace) {
      const order = (a: number[], b: number[]) => {
        for (let k = 0; k < Math.min(a.length, b.length); k++) if (a[k] !== b[k]) return a[k] - b[k];
        return a.length - b.length;
      };
      for (const [path, entry] of [...at.record].sort((x, y) => order(x[0], y[0]))) trace.push(path.length > 1 ? { ...entry, at: path } : entry);
    }
  }
}

/** [`runCall`] at `at` of a call tree. */
async function runAt(d: Descriptor, lib: Lib, docs: Docs, op: string, args: unknown[], at: At): Promise<unknown> {
  const dotted = `${d.name}.${op}`;
  const fail = (code: string, message: string, extra: Record<string, unknown> = {}) => new CapabilityError(code, cut(message), { retryable: RETRYABLE.includes(code), ...extra });
  const operation = operationOf(d.surface, op);
  if (!operation || !d.library.includes(op)) throw fail("provider_error", `${dotted} is no operation the pack's library answers`);
  const shared = at.shared;
  // A call of an operation tagged `@read` writes nothing, nor does
  // anything below it.
  const read = at.read ?? (operation.access === "read" ? dotted : null);
  const readRefusal = (what: string) => (read ? refused("forbidden", `${what} writes, and ${read}, tagged @read, is running: nothing a read calls writes`) : null);
  // 9.4 for a write, for this pack and every pack above it, until a write
  // of the tree landed.
  const unwritable = () => (shared.landed ? null : [d, ...at.above].map(x => x.pack_data_changed).find(Boolean) ?? null);
  const passed = throughJson(args, MAX_CALL_ARGS_BYTES);
  if (!passed) throw fail("invalid_args", `clax.${dotted}: its arguments have no JSON a call takes`);
  let checked: unknown[];
  try {
    checked = checkArgs(d.surface, operation, passed.value as unknown[], dotted);
  } catch (e) {
    throw fail("invalid_args", (e as Error).message);
  }

  // What the call learnt, as the library host keeps it.
  const reads = new Map<string, number | null>();
  let calls = 0;
  // Inner calls that reached the host: each one's place, from 1.
  let placed = 0;
  let wrote = false;
  let overLimit = false;
  let finished = false;
  // The engine's queue of calls made and not yet sent; whether a call is
  // out or a turn is due; and the end of a body that can go no further.
  type Queued = { name: string; args: unknown[]; resolve(v: unknown): void; reject(e: unknown): void };
  const queue: Queued[] = [];
  let busy = false;
  let stuck: string | null = null;
  let stop!: () => void;
  const stopped = new Promise<void>(resolve => { stop = resolve; });
  let broken: CapabilityError | null = null;
  // The call's own host errors, by identity: what they carry is read from
  // here, never from the object.
  const known = new WeakMap<object, Refusal>();
  const hostError = (r: Refusal, retryable = false): Error => {
    const e = new Error(r.message);
    for (const [k, value] of [["name", "HostError"], ["code", r.code], ["retryable", retryable]] as const) Object.defineProperty(e, k, { value, writable: true, configurable: true });
    known.set(e, r);
    return e;
  };
  const sp = d.self_prefixes;
  const refused = (code: string, message: string, index?: number, path?: string): Refusal => ({ code, message, ...(index === undefined ? {} : { index, path }) });
  const fromSite = (e: unknown): Refusal => {
    const c = e as { code?: unknown; message?: unknown; op?: unknown; path?: unknown };
    return refused(typeof c.code === "string" ? c.code : "invalid", typeof c.message === "string" ? c.message : String(e), typeof c.op === "number" ? c.op : undefined, typeof c.path === "string" ? c.path : undefined);
  };

  /** The dependency and the operation below its surface `name` names,
   * when `needs.packs` declares it. */
  const dependencyOp = (name: string): [string, string] | null => {
    const dot = name.indexOf(".");
    if (dot < 0 || name.startsWith("db.")) return null;
    const [dep, below] = [name.slice(0, dot), name.slice(dot + 1)];
    return (d.needs.packs?.[dep] ?? []).includes(below) ? [dep, below] : null;
  };

  /** Inner call `i`, of the dependency operation `name` on `a` (8.10). */
  async function callDependency(i: number, name: string, a: unknown[]): Promise<unknown> {
    const [dep, below] = dependencyOp(name)!;
    const loaded = at.tree.get(dep);
    const declared = loaded ? operationOf(loaded.d.surface, below) : undefined;
    const writes = !declared || declared.access !== "read";
    const earlierWrite = writes && wrote;
    if (writes) wrote = true;
    if (!loaded || !loaded.lib) throw new CapabilityError("unavailable", `the pack ${dep} this library depends on could not be loaded`, { retryable: true });
    if (!declared) throw refused("unknown_op", `clax.${name} is no operation of the pack ${dep}`);
    let c: unknown[];
    try {
      c = checkArgs(loaded.d.surface, declared, a, name);
    } catch (e) {
      throw refused("invalid_args", (e as Error).message);
    }
    if (earlierWrite) throw refused("one_write", `a library call makes at most one write, and this call made one: clax.${name} writes, as a db.batch does`);
    const r = writes ? readRefusal(`clax.${name}`) : null;
    if (r) throw r;
    // The caller's own check, as a write for an operation that writes.
    const why = writes ? unwritable() : null;
    if (why) throw refused("forbidden", why);
    if (at.depth + 1 > PLACE_LEVELS) throw refused("provider_error", `clax.${name}: a chain of calls between packs is at most ${PLACE_LEVELS} deep, and this one would be deeper`);
    const sub: At = { tree: at.tree, depth: at.depth + 1, path: [...at.path, i], record: at.record, shared, above: [d, ...at.above], read };
    try {
      return await runAt(loaded.d, loaded.lib, docs, below, c, sub);
    } catch (e) {
      const ce = e as CapabilityError & { retryable?: boolean };
      if ((ce.code === "unavailable" && ce.retryable) || ce.code === "unknown_outcome") throw new CapabilityError("unavailable", ce.message, { retryable: true });
      // A dependency's failure: the caller's own when it does not catch it.
      throw { ...refused(ce.code, ce.message), below: ce.code === "provider_error" };
    }
  }

  /** Checks and performs inner call `i`, `name` on `a`: its answer, or the
   * refusal it is kept with; a failure of the site is thrown as is. */
  async function perform(i: number, name: string, a: unknown[]): Promise<unknown> {
    if (dependencyOp(name)) return callDependency(i, name, a);
    // Every db.batch that reaches the host is the call's one write.
    const earlierWrite = name === "db.batch" && wrote;
    if (name === "db.batch") wrote = true;
    const declared = operationOf(LIBRARY, name);
    if (!declared) throw refused("unknown_op", `clax.${name} is no operation of a library's clax`);
    let c: unknown[];
    try {
      c = checkArgs(LIBRARY, declared, a, name);
    } catch (e) {
      throw refused("invalid_args", (e as Error).message);
    }
    const collection = typeof c[0] === "string" ? c[0] : "";
    if (name === "db.list") {
      // An `Int` may be negative; a page's size may not.
      const limit = (c[1] as { limit?: unknown } | null)?.limit;
      if (typeof limit === "number" && limit < 0) throw refused("invalid_args", "clax.db.list: argument 2 (opts).limit must be a whole number from 0");
    }
    if (name === "db.batch") {
      const entries = c[0] as Entry[];
      for (const [k, w] of entries.entries()) {
        if (w.if_version !== undefined && w.if_version !== null && w.if_version < 0) throw refused("invalid_args", `clax.db.batch: argument 1 (writes)[${k}].if_version must be a version, a whole number from 0`);
      }
      if (earlierWrite) throw refused("one_write", "a library call makes at most one db.batch, and this call made one: put every write in that one batch");
      const r = readRefusal("clax.db.batch");
      if (r) throw r;
      for (const [k, w] of entries.entries()) {
        const path = `${w.collection}/${w.id}`;
        const of = collectionOf(path);
        if (!covered(d.needs.db.write, of, sp)) throw refused("forbidden", `batch write ${k} (${path}): ${outside(d.name, of, "write", sp)}`, k, path);
      }
      for (const [k, w] of entries.entries()) {
        const path = `${w.collection}/${w.id}`;
        const why = pinRefusal(reads, w, path);
        if (why) throw refused("invalid", `batch write ${k} (${path}): ${why}`, k, path);
      }
      const b = batchRefusal(entries);
      if (b) throw b;
      // 9.4, as a run's write is held to it: another hash than the one in
      // force, whose data is lower, writes nothing; nor does a pack below
      // one that may not.
      const changed = unwritable();
      if (changed) throw refused("forbidden", changed);
      // Answered, or sent and not answered: the batch may have landed (a
      // refused session or a rate limit wrote nothing).
      try {
        const written = await docs.batch(entries);
        shared.landed = true;
        return written;
      } catch (e) {
        if (!isFailure(e) || (e as { landed?: unknown }).landed === true) shared.landed = true;
        throw isFailure(e) ? e : fromSite(e);
      }
    }
    const readCollection = name === "db.get" ? collectionOf(`${collection}/${String(c[1])}`) : collection;
    if (name !== "db.collections" && !covered(d.needs.db.read, readCollection, sp)) throw refused("forbidden", outside(d.name, readCollection, "read", sp));
    try {
      switch (name) {
        case "db.collections": {
          const all = await docs.collections();
          return all.filter(x => covered(d.needs.db.read, x, sp) || covered(d.needs.db.write, x, sp));
        }
        case "db.get": return await docs.get(collection, String(c[1]));
        case "db.list": return await docs.list(collection, c[1] as { limit?: unknown; cursor?: unknown } | null);
        default: return await docs.query(collection, c[1] as Record<string, unknown> | null);
      }
    } catch (e) {
      throw isFailure(e) ? e : fromSite(e);
    }
  }

  /** Notes the documents an answer of `name` to `a` read (8.6). */
  function noteReads(name: string, a: unknown[], answer: unknown) {
    const collection = typeof a[0] === "string" ? a[0] : "";
    const version = (x: unknown) => (x && typeof (x as { version?: unknown }).version === "number" ? (x as { version: number }).version : null);
    if (name === "db.get") reads.set(`${collection}/${String(a[1])}`, version(answer));
    else if (name === "db.list" || name === "db.query") {
      const list = name === "db.list" ? (answer as { docs?: unknown } | null)?.docs : answer;
      if (Array.isArray(list)) for (const x of list) reads.set(`${collection}/${String((x as { id?: unknown }).id)}`, version(x));
    }
  }

  /** Sends the queued call `q` to the host, and settles it with the answer. */
  async function send(q: Queued): Promise<void> {
    if (broken) return q.reject(hostError(fromSite(broken), true));
    // The tree's one call limit, at every level.
    if (!shared.exhausted && shared.calls >= MAX_CALLS) shared.exhausted = `the library call and those of its dependencies made more than their ${MAX_CALLS} host calls`;
    if (shared.exhausted) {
      stop();
      return q.reject(hostError(refused("provider_error", shared.exhausted)));
    }
    shared.calls++;
    const i = ++placed;
    const place = [...at.path, i];
    try {
      const answer = throughJson(await perform(i, q.name, q.args))?.value ?? null;
      at.record.push([place, { op: q.name }]);
      noteReads(q.name, q.args, answer);
      q.resolve(answer);
    } catch (e) {
      // The tree ran out below: this call ends so too, and keeps nothing.
      if (shared.exhausted) {
        stop();
        return q.reject(hostError(refused("provider_error", shared.exhausted)));
      }
      if (isFailure(e)) {
        broken = e as CapabilityError;
        return q.reject(hostError(fromSite(e), true));
      }
      const r = e as Refusal;
      at.record.push([place, { op: q.name, code: r.code, ...(r.index === undefined ? {} : { index: r.index, path: r.path }) }]);
      q.reject(hostError(r));
    }
  }

  /** The engine's turn: the library has run all it could. A body that has
   * settled sends nothing more; else the first queued call goes out, and
   * with none queued the body awaits what never settles. */
  function turn(): void {
    busy = false;
    if (finished) return;
    const q = queue.shift();
    if (!q) {
      stuck = "the script awaited a promise that never settles";
      return stop();
    }
    busy = true;
    void send(q).then(due);
  }
  /** A turn once the page has run what it has queued, unless one is due or a call is out. */
  function due(): void {
    if (finished) busy = false;
    else later(turn);
  }

  /** `clax.<name>(...a)` as the library makes it: refused, or queued. */
  function inner(name: string, a: unknown[]): Promise<unknown> {
    return new Promise((resolve, reject) => {
      if (finished) return reject(hostError(refused("script_finished", "the script has finished; this call was not made")));
      if (calls >= MAX_CALLS) {
        overLimit = true;
        stop();
        return reject(new TypeError(`the script made more than its ${MAX_CALLS} host calls`));
      }
      calls++;
      // The prelude's JSON of the arguments, within the engine's limit.
      const sent = throughJson(a, MAX_CALL_ARGS_BYTES);
      if (!sent) return reject(new TypeError(`clax.${name}: its arguments are not JSON a call takes, within ${MAX_CALL_ARGS_BYTES} bytes`));
      queue.push({ name, args: sent.value as unknown[], resolve, reject });
      if (!busy) { busy = true; later(turn); }
    });
  }

  const ns = (o: Record<string, unknown>) => Object.freeze(Object.assign(Object.create(null), o));
  const clax = ns({
    db: ns({
      collections: (...a: unknown[]) => inner("db.collections", a),
      list: (...a: unknown[]) => inner("db.list", a),
      get: (...a: unknown[]) => inner("db.get", a),
      query: (...a: unknown[]) => inner("db.query", a),
      batch: (...a: unknown[]) => inner("db.batch", a),
    }),
    // Each dependency's declared operations, one namespace a segment.
    ...Object.fromEntries(Object.entries(d.needs.packs ?? {}).map(([dep, ops]) => [dep, namespaceOf(dep, ops, inner)])),
    error(code: unknown, message?: unknown) {
      if (typeof code !== "string" || !CODE.test(code)) throw new TypeError("clax.error: a code is lowercase letters, digits and _, starting with a letter, at most 64 bytes");
      return hostError(refused(code, typeof message === "string" ? message : code));
    },
  });

  let value: unknown;
  let thrown: unknown;
  let threw = false;
  // The engine's first turn comes once the body has run what it can.
  busy = true;
  later(turn);
  const body = lib(clax, op, checked).then(v => { finished = true; value = v; }, e => { finished = true; threw = true; thrown = e; });
  await Promise.race([body, stopped]);
  finished = true;
  const failed = (m: string) => `${dotted} failed in ${d.name}/lib.js: ${m}`;
  if (shared.exhausted) throw fail("provider_error", failed(shared.exhausted));
  if (overLimit) throw fail("provider_error", failed(`the script made more than its ${MAX_CALLS} host calls`));
  if (stuck) throw fail("provider_error", failed(stuck));
  if (broken) {
    const why = (broken as Error).message;
    if (shared.landed) throw fail("unknown_outcome", `clax.${dotted}: its library's write was sent to the store and the call stopped before its outcome was recorded (${why}). It may have taken effect`);
    throw fail("unavailable", why, { retryable: true });
  }
  if (!threw) {
    let json: string | undefined;
    try {
      json = JSON.stringify(value);
    } catch (e) {
      throw fail("provider_error", failed(`it returned a value JSON cannot write: ${(e as Error).message}`));
    }
    let result: unknown = null;
    if (json !== undefined) {
      if (utf8(json) > MAX_RESULT_BYTES) throw fail("invalid_result", `the library returned a value over the result limit of ${MAX_RESULT_BYTES} bytes`);
      if (jsonDepth(json) > MAX_JSON_DEPTH) throw fail("provider_error", failed(`it returned a value nested more than ${MAX_JSON_DEPTH} deep`));
      result = JSON.parse(json);
    }
    try {
      checkResult(d.surface, operation, result, dotted);
    } catch (e) {
      throw fail("invalid_result", `the library returned a value ${dotted}'s result type refuses: ${(e as Error).message}`);
    }
    return result;
  }
  const r = thrown !== null && typeof thrown === "object" ? known.get(thrown) : undefined;
  if (!r) throw fail("provider_error", failed(thrown instanceof Error ? `${thrown.name}: ${thrown.message}` : `it threw ${String(thrown)}`));
  const entry = r.index === undefined ? {} : { op: r.index, path: r.path };
  if (r.code === "conflict" || r.code === "forbidden") throw fail(r.code, r.message, entry);
  if ((r as { below?: boolean }).below) throw fail("provider_error", failed(`a call of another pack's library failed: ${r.message}`));
  if (CORE_CODES.includes(r.code)) throw fail("invalid_result", `the library threw \`${r.code}\`, a code only Clax's core gives: ${r.message}`);
  if (r.code === "unavailable") throw fail("invalid_result", `the library threw \`${r.code}\`, which a library never is: ${r.message}`);
  if ((operation.throws ?? []).includes(r.code)) throw fail(r.code, r.message, entry);
  throw fail("invalid_result", `the library threw \`${r.code}\`, which ${dotted} does not declare: ${r.message}`);
}

/** `clax.<dep>` for the operations `ops` (names below its surface): one
 * frozen, prototype-less namespace a segment, as the sandbox's prelude
 * makes them, each operation an inner call `<dep>.<op>`. */
function namespaceOf(dep: string, ops: readonly string[], inner: (name: string, a: unknown[]) => Promise<unknown>): unknown {
  type Node = Record<string, unknown>;
  const root: Node = Object.create(null);
  for (const op of ops) {
    const segs = op.split(".");
    let at = root;
    for (const s of segs.slice(0, -1)) at = (at[s] ??= Object.create(null)) as Node;
    at[segs[segs.length - 1]] = (...a: unknown[]) => inner(`${dep}.${op}`, a);
  }
  const freeze = (n: Node): Node => {
    for (const v of Object.values(n)) if (typeof v === "object" && v !== null) freeze(v as Node);
    return Object.freeze(n);
  };
  return freeze(root);
}

/** The object `clax.pack(name)` resolves for the pack `d`: one async
 * function per library operation, under its name below the surface, each
 * call a `runCall` of its own, its dependencies among `tree`. */
export function packNamespace(d: Descriptor, lib: Lib | null, docs: Docs, tree: Tree = new Map()): Readonly<Record<string, (...args: unknown[]) => Promise<unknown>>> {
  const ns: Record<string, (...args: unknown[]) => Promise<unknown>> = Object.create(null);
  if (lib) for (const op of d.library) ns[op] = (...args: unknown[]) => runCall(d, lib, docs, op, args, undefined, tree);
  return Object.freeze(ns);
}
