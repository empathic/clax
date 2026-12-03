// The `bot` capability (web/contract/clax-extensions.d.ts `Bot`), page side,
// in the bridge's lazy `bot` part (parts/bot.ts). It speaks the ClaxBot host
// protocol's messages over the page's own site (`/_clax/api/bot/…`,
// docs/contract.md "The `bot` capability"), which names the artifact and the
// viewer itself: the page sends neither.
//
// - `serve(handlers)` registers the page once for each pack it gives handlers
//   for, then long-polls each registration's `serve` (one held at a time, up
//   to the site's own hold); a call's answer goes out at once in a `serve`
//   that does not wait, and a call delivered again while its handler runs, or
//   before its answer was taken, runs no handler twice. A write or an effect
//   runs its handler only once the site has taken this page's `accepted` for
//   it, which it takes from one page once and never sends again: such a
//   handler runs at most once, whatever reloads or tabs; a read's may run
//   more than once. Each handler is given the call's arguments, then
//   `{key, run, op}`.
// - Its requests are this part's own over the site's client (`send`), so a
//   page without `bot` loads none of it.
// - `start(agent, request, options)` starts one of the clax's agents through
//   the page's registration of the agent's pack (registering one that answers
//   nothing when the page serves none of it), whose `serve` carries the run's
//   events (`run.on`) and its end (`run.done`).
// - A registration's ID is kept in `sessionStorage` for each pack, so a
//   reload goes on as it within the site's connection window; a page whose
//   storage throws (a private window) registers anew.
// - The loops stop on `pagehide` (and go on when the page is restored from
//   the back/forward cache), on `stop()`, and for good when the site says
//   the page may no longer serve (the capability withdrawn); a later
//   `serve` or `start` starts them again.
import { CapabilityError, type Rpc, isCapabilityError } from "../rpc";
import { RETRY_MS } from "./retry";
import { type OriginClient, type SiteRelay, originClient } from "./origin-client";

/** Registration IDs as the hub issues them, and runs' (ULIDs). */
const REGISTRATION = /^[0-9a-f]{32}$/;
const ULID = /^[0-7][0-9A-HJKMNP-TV-Z]{25}$/;

/** `v` when `re` matches it, else `invalid_argument` before any request. */
function idOf(v: unknown, re: RegExp, what: string): string {
  if (typeof v !== "string" || !re.test(v)) throw new CapabilityError("invalid_argument", `'${String(v)}' is not ${what}'s ID`);
  return v;
}

/** A refusal of a `bot` route: the site's code as it is (`not_approved`,
 * `unknown_registration`, the start's codes); `unavailable` with none. */
function botError(status: number, err: { code?: string; message?: string }): CapabilityError {
  if (err.code) return new CapabilityError(err.code, err.message ?? err.code);
  return new CapabilityError("unavailable", err.message ?? (status ? `HTTP ${status}` : "the site could not be reached"));
}

/** The site's `bot` routes, by the names this module calls them. */
function route(method: string, args: unknown[]): [string, unknown] {
  switch (method) {
    case "register": return ["bot/pages", args[0]];
    case "serve": return [`bot/pages/${idOf(args[0], REGISTRATION, "a registration")}/serve`, args[1]];
    case "start": return ["bot/runs", args[0]];
    case "cancel": return [`bot/runs/${idOf(args[0], ULID, "a run")}/cancel`, {}];
  }
  throw new CapabilityError("capability_removed", `bot.${method} is not part of this runtime`);
}

export const BOT_METHODS = ["serve", "start"] as const;

/** The longest the site holds a `serve` (the hub's `serve_wait_ms`); asking
 * for longer gets no more. */
export const SERVE_WAIT_MS = 12_000;
const STORED = "clax:bot:registration:";
const DOTTED = /^[a-z][a-z0-9_]*(\.[a-zA-Z_][A-Za-z0-9_]*)+$/;
/** Refusals after which a page serves no more: `bot` is no longer the page's. */
const FINAL = new Set(["not_declared", "not_approved", "owner_only", "pages_only", "not_yet", "unknown_pack", "not_page_operation"]);

type Handler = (...args: unknown[]) => unknown;
type WireCall = { id: string; call: "read" | "write" | "effect"; run: string; op: string; args?: unknown[]; key?: string };
type WireEnded = { id: string; call: "ended"; run: string; end: Record<string, { code?: string; reason?: string }>; result?: unknown };
type WireEvent = { call: "event"; run: string; event: { type?: string } & Record<string, unknown> };
type Delivery = WireCall | WireEnded | WireEvent | { call?: string; id?: string };
type Answer = { id: string; result?: unknown; error?: { code: string; message: string }; accepted?: true };
export type BotEvent = { type: string } & Record<string, unknown>;

/** One run a page started, as `start` answers it. */
type RunHandle = {
  readonly id: string;
  on(event: "step" | "parked" | "resumed", f: (e: BotEvent) => void): () => void;
  readonly done: Promise<unknown>;
  cancel(): Promise<void>;
};

/** One registration of one pack. */
type Page = {
  pack: string;
  operations: string[];
  registration: string | null;
  /** Registered (or being registered) under its current operations. */
  ready: Promise<void> | null;
  looping: boolean;
  /** Answers to send with the next `serve`. */
  answers: Answer[];
  /** Calls whose handler runs, or whose answer has not been taken yet. */
  busy: Set<string>;
};

type RunState = { listeners: Map<string, Set<(e: BotEvent) => void>>; settle: (ok: boolean, v: unknown) => void; ended: boolean };

function stored(pack: string): string | null {
  try { return sessionStorage.getItem(STORED + pack); } catch { return null; }
}
function store(pack: string, id: string | null): void {
  try {
    if (id) sessionStorage.setItem(STORED + pack, id);
    else sessionStorage.removeItem(STORED + pack);
  } catch { /* a page without storage registers anew */ }
}

/** How a run ended, as `run.done` rejects: its end's name, `cancelled` for a
 * stop a person asked for. */
export function endError(end: WireEnded["end"]): CapabilityError | null {
  const [name, body] = Object.entries(end ?? {})[0] ?? ["failed", {}];
  if (name === "finished") return null;
  if (name === "stopped") return new CapabilityError(body?.reason === "cancelled" ? "cancelled" : "stopped", body?.reason ?? "the run was stopped");
  if (name === "gave_up") return new CapabilityError("gave_up", body?.reason || body?.code || "the run gave up");
  return new CapabilityError("failed", body?.code ?? "the run could not go on");
}

/** The thrown value of a handler as the hub takes it: a declared code it
 * carries, else `provider_error` (which the hub settles as an invalid result). */
function failure(e: unknown): { code: string; message: string } {
  const code = e && typeof e === "object" && typeof (e as { code?: unknown }).code === "string" ? (e as { code: string }).code : "provider_error";
  const message = e instanceof Error ? e.message : String(e);
  return { code, message: message || code };
}

/** `use("bot")`: over the page's own site (its writes relayed by the
 * framing shell, `site.fetch`, when `shell` is given, as the Clax app's
 * pages need), [`botFor`]. */
export function botUse(shell: Pick<Rpc, "call"> | false): Promise<Readonly<Record<string, unknown>> | null> {
  const relay: SiteRelay | undefined = shell ? r => shell.call("site", "fetch", [r]) as ReturnType<SiteRelay> : undefined;
  return botFor(originClient(new URL(location.origin), relay));
}

/** The namespace over `client` when the site's declaration in force has
 * `bot` and the server serves it to its caller (whoami's `answers_for`:
 * on a person's own Clax its owner, on a hosted one the page's maker);
 * else null (also when either cannot be read). */
export async function botFor(client: OriginClient): Promise<Readonly<Record<string, unknown>> | null> {
  const [a, w] = await Promise.all([client.call("artifact", "get", []).catch(() => null), client.call("user", "whoami", []).catch(() => null)]);
  const declared = (a as { capabilities?: Record<string, unknown> } | null)?.capabilities;
  if (!declared || !Object.hasOwn(declared, "bot") || (w as { answers_for?: unknown } | null)?.answers_for !== true) return null;
  return botNamespace(client);
}

/** The `bot` namespace over the site's client. */
export function botNamespace(client: OriginClient): Readonly<Record<string, unknown>> {
  const pages = new Map<string, Page>();
  const runs = new Map<string, RunState>();
  let handlers: Record<string, Handler> | null = null;
  /** Why the loops stopped: the page was hidden, or the site refused it. */
  let stopped: false | "hidden" | "refused" = false;
  /** Starts waiting for their answer, and the ends delivered meanwhile of
   * runs not yet known: a run may end before its start is answered. */
  let starting = 0;
  const early = new Map<string, WireEnded>();

  const call = (method: string, args: unknown[]) => {
    const [path, body] = route(method, args);
    return client.send(path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body ?? {}) }, botError);
  };

  function pageOf(pack: string): Page {
    let p = pages.get(pack);
    if (!p) pages.set(pack, (p = { pack, operations: [], registration: stored(pack), ready: null, looping: false, answers: [], busy: new Set() }));
    return p;
  }

  async function register(p: Page): Promise<void> {
    const once = (registration: string | null) => call("register", [{ pack: p.pack, registration, operations: p.operations }]) as Promise<{ registration: string }>;
    let r: { registration: string };
    try {
      r = await once(p.registration);
    } catch (e) {
      // A registration the site no longer holds: a new one.
      if (!p.registration || !isCapabilityError(e) || e.code !== "unknown_registration") throw e;
      r = await once(null);
    }
    p.registration = r.registration;
    store(p.pack, r.registration);
  }

  /** `p` registered under its operations now, and serving. */
  function ensure(p: Page): Promise<void> {
    p.ready ??= register(p).catch(e => { p.ready = null; throw e; });
    return p.ready.then(() => { if (!p.looping) void loop(p); });
  }

  /** Settles run `r` as its end `e` says, once. */
  function end(r: RunState, e: WireEnded): void {
    if (r.ended) return;
    r.ended = true;
    const err = endError(e.end);
    r.settle(!err, err ?? e.result ?? null);
  }

  function deliver(p: Page, deliveries: Delivery[]): void {
    for (const d of deliveries) {
      if (d.call === "event") {
        const e = d as WireEvent;
        const r = runs.get(e.run);
        const type = typeof e.event?.type === "string" ? e.event.type : "";
        for (const f of [...(r?.listeners.get(type) ?? [])]) { try { f(Object.freeze({ ...e.event, type })); } catch (err) { reportError(err); } }
      } else if (d.call === "ended") {
        const e = d as WireEnded;
        const r = runs.get(e.run);
        if (r) end(r, e);
        else if (starting) early.set(e.run, e);
        // It says the page has it: the site delivers it no more.
        answer(p, { id: e.id, result: null });
      } else if (d.call === "read" || d.call === "write" || d.call === "effect") {
        void runHandler(p, d as WireCall);
      }
    }
  }

  async function runHandler(p: Page, c: WireCall): Promise<void> {
    if (p.busy.has(c.id)) return;
    p.busy.add(c.id);
    const name = `${p.pack}.${c.op}`;
    const h = handlers?.[name];
    // A write or an effect: this page takes it first, and runs its handler
    // only once the site has taken that (never twice, never in two tabs).
    if (h && c.call !== "read" && !(await taken(p, c.id))) {
      p.busy.delete(c.id);
      return;
    }
    try {
      if (!h) throw new CapabilityError("unavailable", `this page does not answer ${name} now`);
      answer(p, { id: c.id, result: (await h(...(c.args ?? []), Object.freeze({ key: c.key ?? "", run: c.run, op: name }))) ?? null });
    } catch (e) {
      answer(p, { id: c.id, error: failure(e) });
    }
  }

  /** Whether the site took this page's `accepted` for call `id`: sent at
   * once, alone; false when it did not answer or listed it as not taken. */
  async function taken(p: Page, id: string): Promise<boolean> {
    try {
      const r = (await call("serve", [p.registration, { wait_ms: 0, answers: [{ id, accepted: true }] }])) as { calls?: Delivery[]; ignored?: string[] };
      deliver(p, r?.calls ?? []);
      return !(r?.ignored ?? []).includes(id);
    } catch {
      return false;
    }
  }

  /** Sends `a` now, in a `serve` that does not wait. */
  function answer(p: Page, a: Answer): void {
    p.answers.push(a);
    void flush(p);
  }

  async function serveOnce(p: Page, wait: number): Promise<Delivery[]> {
    const answers = p.answers.splice(0);
    try {
      const r = (await call("serve", [p.registration, { wait_ms: wait, answers }])) as { calls?: Delivery[] };
      for (const a of answers) p.busy.delete(a.id);
      return r?.calls ?? [];
    } catch (e) {
      p.answers.unshift(...answers);
      throw e;
    }
  }

  async function flush(p: Page): Promise<void> {
    if (!p.answers.length || stopped || !p.registration) return;
    try { deliver(p, await serveOnce(p, 0)); } catch { /* sent again with the next serve */ }
  }

  async function loop(p: Page): Promise<void> {
    p.looping = true;
    let failures = 0;
    try {
      while (!stopped && pages.get(p.pack) === p) {
        try {
          // Registered again once the site no longer holds the registration.
          if (!p.registration) await ensure(p);
          deliver(p, await serveOnce(p, SERVE_WAIT_MS));
          failures = 0;
        } catch (e) {
          const code = isCapabilityError(e) ? e.code : "unavailable";
          if (code === "unknown_registration") {
            p.registration = null;
            store(p.pack, null);
            p.ready = null;
            continue;
          }
          if (FINAL.has(code)) {
            stopAll("refused");
            return;
          }
          failures++;
          await new Promise(r => setTimeout(r, RETRY_MS[Math.min(failures, RETRY_MS.length) - 1]));
        }
      }
    } finally {
      p.looping = false;
    }
  }

  function stopAll(why: "hidden" | "refused"): void {
    stopped = why;
    if (why === "refused") for (const pack of pages.keys()) store(pack, null);
  }
  if (typeof addEventListener === "function") {
    addEventListener("pagehide", () => { if (stopped !== "refused") stopAll("hidden"); });
    // Restored from the back/forward cache: each registration is served again.
    addEventListener("pageshow", e => {
      if (!(e as PageTransitionEvent).persisted || stopped !== "hidden") return;
      stopped = false;
      for (const p of pages.values()) if (p.ready) void ensure(p).catch(() => {});
    });
  }

  async function serve(given: unknown) {
    if (!given || typeof given !== "object" || Array.isArray(given)) throw new CapabilityError("invalid_argument", "serve takes an object of handlers, by dotted operation name");
    if (handlers) throw new CapabilityError("invalid_argument", "this page serves already: stop() it first");
    const byPack = new Map<string, string[]>();
    const own: Record<string, Handler> = {};
    for (const [name, h] of Object.entries(given as Record<string, unknown>)) {
      if (!DOTTED.test(name)) throw new CapabilityError("invalid_argument", `${name} is not a dotted operation name (board.selection)`);
      if (typeof h !== "function") throw new CapabilityError("invalid_argument", `the handler of ${name} is not a function`);
      own[name] = h as Handler;
      const pack = name.slice(0, name.indexOf("."));
      byPack.set(pack, [...(byPack.get(pack) ?? []), name]);
    }
    if (!byPack.size) throw new CapabilityError("invalid_argument", "serve takes at least one handler");
    handlers = own;
    stopped = false;
    try {
      for (const [pack, ops] of byPack) {
        const p = pageOf(pack);
        p.operations = ops;
        // Registered before under other operations: registered again.
        if (p.ready) p.ready = null;
        await ensure(p);
      }
    } catch (e) {
      handlers = null;
      throw e;
    }
    const operations = Object.freeze(Object.keys(own));
    return Object.freeze({
      operations,
      /** Stops answering: each registration is made again with no
       * operation, so no run's call is offered to this page; a call it
       * was sent already is answered `unavailable`. The runs it started
       * are still heard of. */
      async stop() {
        handlers = null;
        await Promise.all([...pages.values()].map(p => {
          p.operations = [];
          p.ready = null;
          return ensure(p).catch(() => {});
        }));
      },
    });
  }

  async function start(agent: unknown, request: unknown, options: unknown = {}) {
    if (typeof agent !== "string" || !agent) throw new CapabilityError("invalid_argument", "start takes an agent's name: <pack>/<agent> or clax:agents/<name>");
    const o = (options ?? {}) as { allow?: unknown };
    if (o.allow !== undefined && !(Array.isArray(o.allow) && o.allow.every(x => typeof x === "string"))) throw new CapabilityError("invalid_argument", "options.allow is an array of patterns");
    // The agent's pack, whose registration hears of the run: a variant's is
    // the one pack the page is registered for.
    const variant = agent.startsWith("clax:agents/");
    const pack = variant ? (pages.size === 1 ? [...pages.keys()][0] : null) : agent.slice(0, agent.indexOf("/"));
    if (!pack) throw new CapabilityError("invalid_argument", "to start a variant, serve (or start an agent of) its base pack first");
    stopped = false;
    const p = pageOf(pack);
    await ensure(p);
    const body: Record<string, unknown> = { agent, request, registration: p.registration };
    if (o.allow !== undefined) body.allow = o.allow;
    starting++;
    let run: { id: string };
    let ended: WireEnded | undefined;
    try {
      ({ run } = (await call("start", [body])) as { run: { id: string } });
      ended = early.get(run.id);
    } finally {
      if (!--starting) early.clear();
    }
    let settle!: RunState["settle"];
    const done = new Promise<unknown>((ok, no) => { settle = (good, v) => (good ? ok(v) : no(v)); });
    // A page that never reads `done` leaves no unhandled rejection.
    done.catch(() => {});
    const state: RunState = { listeners: new Map(), settle, ended: false };
    runs.set(run.id, state);
    if (ended) end(state, ended);
    const handle: RunHandle = {
      id: run.id,
      on(event, f) {
        if (!["step", "parked", "resumed"].includes(event) || typeof f !== "function") throw new CapabilityError("invalid_argument", "on takes \"step\", \"parked\" or \"resumed\" and a function");
        let set = state.listeners.get(event);
        if (!set) state.listeners.set(event, (set = new Set()));
        set.add(f);
        return () => { set!.delete(f); };
      },
      done,
      async cancel() { await call("cancel", [run.id]); },
    };
    return Object.freeze(handle);
  }

  return Object.freeze({ serve, start });
}
