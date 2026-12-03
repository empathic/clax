import { afterEach, describe, expect, it, vi } from "vitest";
import { SERVE_WAIT_MS, botFor, botNamespace, endError } from "../src/caps/bot";
import { RETRY_MS } from "../src/caps/retry";
import { settled } from "../../shell/src/test/settled";
import type { OriginClient } from "../src/caps/origin-client";
import { CapabilityError } from "../src/rpc";

const REG = "a".repeat(32);
const RUN = "01J0000000000000000000000R";

type Sent = { method: string; args: unknown[] };

/** The route a `bot` request went to, as the method and arguments the
 * module names it by. */
function routeOf(path: string, body: unknown): Sent {
  const seg = path.split("/");
  if (path === "bot/pages") return { method: "register", args: [body] };
  if (path.endsWith("/serve")) return { method: "serve", args: [seg[2], body] };
  if (path === "bot/runs") return { method: "start", args: [body] };
  if (path.endsWith("/cancel")) return { method: "cancel", args: [seg[2]] };
  return { method: path, args: [body] };
}

/** A site whose `bot` routes the test answers: each held `serve` waits for
 * `deliver`; a `serve` that does not wait answers at once, listing as not
 * taken each `accepted` `refuse` names. */
function fakeSite(opts: { register?: (body: { pack: string; registration: string | null; operations: string[] }) => unknown; refuse?: Set<string>; start?: () => unknown } = {}) {
  const sent: Sent[] = [];
  const held: { ok: (v: unknown) => void; no: (e: unknown) => void }[] = [];
  const client: OriginClient = {
    async call(cap: string, method: string) { throw new CapabilityError("capability_removed", `${cap}.${method}`); },
    async send(path: string, init: RequestInit) {
      const { method, args } = routeOf(path, JSON.parse(String(init.body ?? "{}")));
      sent.push({ method, args });
      switch (method) {
        case "register":
          return opts.register ? opts.register(args[0] as never) : { registration: REG };
        case "serve":
          if ((args[1] as { wait_ms: number }).wait_ms === 0) {
            const answers = (args[1] as { answers: { id: string; accepted?: boolean }[] }).answers;
            return { calls: [], ignored: answers.filter(a => a.accepted && opts.refuse?.has(a.id)).map(a => a.id) };
          }
          return new Promise((ok, no) => held.push({ ok, no }));
        case "start":
          return opts.start ? opts.start() : { run: { id: RUN } };
        case "cancel":
          return { run: { id: RUN, status: "cancelled" } };
      }
      throw new CapabilityError("capability_removed", method);
    },
    socket() { throw new Error("no socket"); },
  };
  return {
    client,
    sent,
    /** Answers the oldest held `serve` with `calls`. */
    async deliver(calls: unknown[]) {
      await vi.waitFor(() => expect(held.length).toBeGreaterThan(0));
      held.shift()!.ok({ calls });
    },
    /** Refuses the oldest held `serve` with `e`. */
    async fail(e: unknown) {
      await vi.waitFor(() => expect(held.length).toBeGreaterThan(0));
      held.shift()!.no(e);
    },
    /** How many `serve`s the site holds now. */
    held: () => held.length,
    /** The answers the page has sent so far, in order. */
    answers: () => sent.filter(s => s.method === "serve").flatMap(s => (s.args[1] as { answers: unknown[] }).answers),
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  try { sessionStorage.clear(); } catch { /* none */ }
});

describe("bot.serve", () => {
  it("registers each pack with its handlers and answers calls with their results, thrown codes, or provider_error", async () => {
    const site = fakeSite();
    const bot = botNamespace(site.client) as { serve(h: unknown): Promise<{ operations: string[] }> };
    const serving = await bot.serve({
      "board.selection": () => ["c1"],
      "board.ask": async (q: string) => { const e = new Error(`no to ${q}`) as Error & { code: string }; e.code = "declined"; throw e; },
      "board.broken": () => { throw new Error("oops"); },
    });
    expect([...serving.operations].sort()).toEqual(["board.ask", "board.broken", "board.selection"]);
    expect(site.sent[0]).toEqual({ method: "register", args: [{ pack: "board", registration: null, operations: ["board.selection", "board.ask", "board.broken"] }] });
    await site.deliver([
      { id: "c1", call: "read", run: RUN, op: "selection", args: [] },
      { id: "c2", call: "read", run: RUN, op: "ask", args: ["Which?"] },
      { id: "c3", call: "read", run: RUN, op: "broken", args: [] },
      { id: "c4", call: "read", run: RUN, op: "unknown", args: [] },
    ]);
    await vi.waitFor(() => expect(site.answers()).toHaveLength(4));
    expect(site.answers()).toEqual(expect.arrayContaining([
      { id: "c1", result: ["c1"] },
      { id: "c2", error: { code: "declined", message: "no to Which?" } },
      { id: "c3", error: { code: "provider_error", message: "oops" } },
      { id: "c4", error: { code: "unavailable", message: "this page does not answer board.unknown now" } },
    ]));
    // The held serves wait as long as the site holds any.
    const holds = site.sent.filter(s => s.method === "serve" && (s.args[1] as { wait_ms: number }).wait_ms > 0);
    expect(holds.every(s => (s.args[1] as { wait_ms: number }).wait_ms === SERVE_WAIT_MS)).toBe(true);
  });

  it("takes a write before its handler runs, which is given the call's key, and runs it at most once across reloads and tabs", async () => {
    const site = fakeSite({ refuse: new Set(["w2"]) });
    const seen: unknown[][] = [];
    const bot = botNamespace(site.client) as { serve(h: unknown): Promise<unknown> };
    await bot.serve({ "board.move": (...a: unknown[]) => { seen.push(a); return { id: "c1" }; } });
    await site.deliver([{ id: "w1", call: "write", run: RUN, op: "move", args: ["c1", "Done"], key: `${RUN}:1:0` }]);
    await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "w1", result: { id: "c1" } }));
    // `accepted` went out alone before the handler ran.
    const order = site.answers().map(a => (a as { id: string; accepted?: boolean }).accepted ? "accepted" : "answered");
    expect(order).toEqual(["accepted", "answered"]);
    expect(seen).toEqual([["c1", "Done", { key: `${RUN}:1:0`, run: RUN, op: "board.move" }]]);
    // Another tab (or this one reloaded) is delivered a write the site
    // says another page took: its handler does not run.
    await site.deliver([{ id: "w2", call: "write", run: RUN, op: "move", args: ["c2", "Done"], key: `${RUN}:1:1` }]);
    await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "w2", accepted: true }));
    expect(seen).toHaveLength(1);
    expect(site.answers()).not.toContainEqual(expect.objectContaining({ id: "w2", result: expect.anything() }));
  });

  it("runs a call delivered again while its handler runs once", async () => {
    const site = fakeSite();
    let release!: (v: unknown) => void;
    const handler = vi.fn(() => new Promise(r => { release = r; }));
    const bot = botNamespace(site.client) as { serve(h: unknown): Promise<unknown> };
    await bot.serve({ "board.ask": handler });
    const call = { id: "c1", call: "read", run: RUN, op: "ask", args: ["?"] };
    await site.deliver([call]);
    await site.deliver([call]);
    await vi.waitFor(() => expect(handler).toHaveBeenCalledTimes(1));
    release("yes");
    await vi.waitFor(() => expect(site.answers()).toEqual([{ id: "c1", result: "yes" }]));
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("refuses a malformed handler, a second serving, and goes on as a kept registration", async () => {
    const site = fakeSite();
    const bot = botNamespace(site.client) as { serve(h: unknown): Promise<{ stop(): Promise<void> }> };
    await expect(bot.serve({ selection: () => 1 })).rejects.toMatchObject({ code: "invalid_argument" });
    await expect(bot.serve({ "board.selection": 1 })).rejects.toMatchObject({ code: "invalid_argument" });
    await expect(bot.serve({})).rejects.toMatchObject({ code: "invalid_argument" });
    const s = await bot.serve({ "board.selection": () => [] });
    await expect(bot.serve({ "board.selection": () => [] })).rejects.toMatchObject({ code: "invalid_argument" });
    expect(sessionStorage.getItem("clax:bot:registration:board")).toBe(REG);
    // Stopped: registered again with no operation, so no call is offered.
    await s.stop();
    expect(site.sent.filter(x => x.method === "register").at(-1)!.args[0]).toEqual({ pack: "board", registration: REG, operations: [] });
    // A reload goes on as the kept registration.
    const again = fakeSite();
    await (botNamespace(again.client) as { serve(h: unknown): Promise<unknown> }).serve({ "board.selection": () => [] });
    expect((again.sent[0].args[0] as { registration: string }).registration).toBe(REG);
  });

  it("registers anew when the kept registration is gone, and works with no storage at all", async () => {
    sessionStorage.setItem("clax:bot:registration:board", "b".repeat(32));
    const site = fakeSite({
      register: b => {
        if (b.registration) throw new CapabilityError("unknown_registration", "gone");
        return { registration: REG };
      },
    });
    await (botNamespace(site.client) as { serve(h: unknown): Promise<unknown> }).serve({ "board.selection": () => [] });
    expect(site.sent.filter(s => s.method === "register").map(s => (s.args[0] as { registration: string | null }).registration)).toEqual(["b".repeat(32), null]);
    // Private mode: storage throws; the page still serves.
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("denied"); });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("denied"); });
    const quiet = fakeSite();
    const s = await (botNamespace(quiet.client) as { serve(h: unknown): Promise<{ operations: string[] }> }).serve({ "board.selection": () => [] });
    expect(s.operations).toEqual(["board.selection"]);
  });

  it("registers again when the site no longer holds its registration, backing off while that fails, and goes on serving", async () => {
    vi.useFakeTimers();
    try {
      const NEXT = "c".repeat(32);
      let registers = 0;
      const site = fakeSite({
        register: () => {
          registers++;
          if (registers === 2) throw new CapabilityError("unavailable", "the site could not be reached");
          return { registration: registers === 1 ? REG : NEXT };
        },
      });
      await (botNamespace(site.client) as { serve(h: unknown): Promise<unknown> }).serve({ "board.selection": () => ["c1"] });
      await site.fail(new CapabilityError("unknown_registration", "gone"));
      await vi.waitFor(() => expect(registers).toBe(2));
      // Tried again after the back-off a failed serve takes.
      await vi.advanceTimersByTimeAsync(RETRY_MS[0]);
      await vi.waitFor(() => expect(registers).toBe(3));
      await site.deliver([{ id: "c1", call: "read", run: RUN, op: "selection", args: [] }]);
      await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "c1", result: ["c1"] }));
      expect(site.sent.filter(s => s.method === "serve").at(-1)!.args[0]).toBe(NEXT);
    } finally {
      vi.useRealTimers();
    }
  });

  it("goes on serving when a page hidden on pagehide is restored from the back/forward cache", async () => {
    const site = fakeSite();
    await (botNamespace(site.client) as { serve(h: unknown): Promise<unknown> }).serve({ "board.selection": () => ["c1"] });
    await vi.waitFor(() => expect(site.held()).toBe(1));
    dispatchEvent(new Event("pagehide"));
    // The held serve ends; the loop holds no other.
    await site.deliver([]);
    await settled();
    expect(site.held()).toBe(0);
    dispatchEvent(Object.assign(new Event("pageshow"), { persisted: true }));
    await site.deliver([{ id: "c1", call: "read", run: RUN, op: "selection", args: [] }]);
    await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "c1", result: ["c1"] }));
  });
});

describe("bot.start", () => {
  it("starts through the page's registration of the agent's pack, and its run's events and end reach it", async () => {
    const site = fakeSite();
    const bot = botNamespace(site.client) as { start(a: string, r: unknown, o?: unknown): Promise<{ id: string; on(e: string, f: (x: unknown) => void): () => void; done: Promise<unknown>; cancel(): Promise<void> }> };
    const run = await bot.start("board/groomer", { ask: "Tidy" }, { allow: ["board.cards"] });
    expect(run.id).toBe(RUN);
    // A page that serves nothing of the pack registers it to hear of its runs.
    expect(site.sent[0]).toEqual({ method: "register", args: [{ pack: "board", registration: null, operations: [] }] });
    expect(site.sent.find(s => s.method === "start")!.args[0]).toEqual({ agent: "board/groomer", request: { ask: "Tidy" }, registration: REG, allow: ["board.cards"] });
    const steps: unknown[] = [];
    const off = run.on("step", e => steps.push(e));
    await site.deliver([
      { call: "event", run: RUN, event: { type: "step", step: 1, kind: "turn" } },
      { call: "event", run: "other", event: { type: "step", step: 9, kind: "turn" } },
    ]);
    await vi.waitFor(() => expect(steps).toEqual([{ type: "step", step: 1, kind: "turn" }]));
    off();
    await site.deliver([
      { call: "event", run: RUN, event: { type: "step", step: 2, kind: "script" } },
      { id: "e1", call: "ended", run: RUN, end: { finished: {} }, result: { summary: "Done", moved: [] } },
    ]);
    await expect(run.done).resolves.toEqual({ summary: "Done", moved: [] });
    expect(steps).toHaveLength(1);
    // The end is acknowledged.
    await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "e1", result: null }));
    await run.cancel();
    expect(site.sent.at(-1)).toEqual({ method: "cancel", args: [RUN] });
  });

  it("settles a run whose end comes before its start is answered", async () => {
    let answerStart!: (v: unknown) => void;
    const site = fakeSite({ start: () => new Promise(r => { answerStart = r; }) });
    const bot = botNamespace(site.client) as { start(a: string, r: unknown): Promise<{ done: Promise<unknown> }> };
    const started = bot.start("board/groomer", {});
    await vi.waitFor(() => expect(site.sent.some(s => s.method === "start")).toBe(true));
    await site.deliver([{ id: "e1", call: "ended", run: RUN, end: { finished: {} }, result: { summary: "Done" } }]);
    await vi.waitFor(() => expect(site.answers()).toContainEqual({ id: "e1", result: null }));
    answerStart({ run: { id: RUN } });
    const run = await started;
    let result: unknown;
    void run.done.then(v => { result = v; });
    await vi.waitFor(() => expect(result).toEqual({ summary: "Done" }));
  });

  it("hears of a run started after pagehide stopped its loops", async () => {
    const site = fakeSite();
    const bot = botNamespace(site.client) as { start(a: string, r: unknown): Promise<{ done: Promise<unknown> }> };
    await bot.start("board/groomer", {});
    await vi.waitFor(() => expect(site.held()).toBe(1));
    dispatchEvent(new Event("pagehide"));
    await site.deliver([]);
    // The loop has ended.
    await settled();
    expect(site.held()).toBe(0);
    const run = await bot.start("board/groomer", {});
    await site.deliver([{ id: "e1", call: "ended", run: RUN, end: { finished: {} }, result: { summary: "Done" } }]);
    await expect(run.done).resolves.toEqual({ summary: "Done" });
  });

  it("rejects done with how the run ended", () => {
    expect(endError({ finished: {} })).toBeNull();
    expect(endError({ gave_up: { code: "gave_up", reason: "stuck" } })).toMatchObject({ code: "gave_up", message: "stuck" });
    expect(endError({ stopped: { reason: "cancelled" } })).toMatchObject({ code: "cancelled" });
    expect(endError({ stopped: { reason: "run_cap" } })).toMatchObject({ code: "stopped" });
    expect(endError({ failed: { code: "bindings_invalid" } })).toMatchObject({ code: "failed", message: "bindings_invalid" });
  });

  it("refuses a malformed start, a variant with no pack served, and keeps the site's refusal codes", async () => {
    const site = fakeSite();
    const bot = botNamespace(site.client) as { start(a: unknown, r: unknown, o?: unknown): Promise<unknown> };
    await expect(bot.start("", {})).rejects.toMatchObject({ code: "invalid_argument" });
    await expect(bot.start("board/groomer", {}, { allow: "board.*" })).rejects.toMatchObject({ code: "invalid_argument" });
    await expect(bot.start("clax:agents/mine", {})).rejects.toMatchObject({ code: "invalid_argument" });
    const refusing: OriginClient = {
      call: async (_c, m) => { throw new Error(m); },
      send: async path => { if (path === "bot/pages") throw new CapabilityError("not_approved", "bot waits for approval"); throw new Error(path); },
      socket() { throw new Error("no"); },
    };
    await expect((botNamespace(refusing) as typeof bot).start("board/groomer", {})).rejects.toMatchObject({ code: "not_approved" });
  });
});

describe("use(\"bot\")", () => {
  /** A site client that answers the declaration and the caller. */
  const siteOf = (capabilities: unknown, whoami: unknown): OriginClient => ({
    call: async (cap: string, method: string) => {
      if (`${cap}.${method}` === "artifact.get") return capabilities instanceof Error ? Promise.reject(capabilities) : { capabilities };
      if (`${cap}.${method}` === "user.whoami") return whoami instanceof Error ? Promise.reject(whoami) : whoami;
      throw new Error(method);
    },
    send: async () => { throw new Error("no request"); },
    socket() { throw new Error("no socket"); },
  });
  const owner = { kind: "owner", level: "admin", can_edit: true, answers_for: true };

  it("is the namespace when the declaration in force has bot and the server serves it to the caller, else null", async () => {
    expect(Object.keys((await botFor(siteOf({ bot: {} }, owner))) as object).sort()).toEqual(["serve", "start"]);
    // A hosted Clax's maker is a person the server answers for.
    const maker = { kind: "person", id: "p1", level: "admin", can_edit: true, answers_for: true };
    expect(Object.keys((await botFor(siteOf({ bot: {} }, maker))) as object).sort()).toEqual(["serve", "start"]);
    // Not declared, or waiting for approval (the declaration in force leaves it out).
    expect(await botFor(siteOf({}, owner))).toBeNull();
    // Anyone the server does not answer for: the instance's owner at another's
    // page, another person, a guest, a link viewer, a visitor.
    for (const kind of ["owner", "person", "guest", "link", "visitor"]) expect(await botFor(siteOf({ bot: {} }, { kind, level: "view", can_edit: false, answers_for: false }))).toBeNull();
    // A server that does not say is not taken to answer for the caller.
    expect(await botFor(siteOf({ bot: {} }, { kind: "owner", level: "admin", can_edit: true }))).toBeNull();
    // Either could not be read.
    expect(await botFor(siteOf({ bot: {} }, new CapabilityError("unavailable", "x")))).toBeNull();
    expect(await botFor(siteOf(new CapabilityError("unavailable", "x"), owner))).toBeNull();
  });
});
