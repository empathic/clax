import { afterEach, describe, expect, it, vi } from "vitest";
import { NAMESPACES, type Namespaces } from "../src/namespaces";
import { type UseContext, resolveUse } from "../src/caps/resolve";
import { type Grant, installGlobals, makeClax } from "../src/clax";
import { commentsContext } from "../src/comments-context";
import { parseContract } from "../src/meta";
import { CapabilityError, Rpc, USE_TIMEOUT_MS } from "../src/rpc";

type Fn = (...args: unknown[]) => unknown;
type Ns = Record<string, Fn & Record<string, unknown>> & { available: Promise<boolean>; version: string | null; onAvailable(cb: (a: boolean) => void): () => void };
type Clax = Record<string, unknown> & { contract: string; assetUrl(id: string): string };
const ns = (clax: Clax, name: string) => clax[name] as Ns;
const noChange = () => {};
const notGranted = { name: "HostError", code: "not_granted", retryable: false };

/** A stand-in for `db` 1.x's namespace: what each call reached, tagged with the major (`tag`). */
function fakeDb(tag: string, log: string[] = []) {
  const doc = (path: string) => ({
    id: path.slice(path.lastIndexOf("/") + 1),
    path,
    get: async () => ({ path, tag }),
    onSnapshot: (next: Fn) => { log.push(`sub ${path}`); next({ path, tag }); return () => { log.push(`unsub ${path}`); }; },
  });
  const query = (path: string, filters: string[] = []) => ({
    path,
    where: (...a: unknown[]) => query(path, [...filters, a.join("")]),
    get: async () => ({ path, filters, tag }),
    onSnapshot: (next: Fn) => { log.push(`sub ${path}`); next({ path, filters, tag }); return () => { log.push(`unsub ${path}`); }; },
    doc: (id: string) => doc(`${path}/${id}`),
  });
  return { doc, collection: (path: string) => query(path), artifact: () => ({ doc, collection: (path: string) => query(path) }) };
}

/** A stand-in for `room` 1.x's namespace. */
function fakeRoom(log: string[] = []) {
  return {
    on: (topic: string, handler: Fn) => { log.push(`on ${topic}`); handler({ topic }); return () => { log.push(`off ${topic}`); }; },
    emit: async (topic: string) => `emitted ${topic}`,
    peers: () => [{ peer: "p1" }],
    connected: () => true,
  };
}

/** `resolve` answering each name from `grants` (absent: refused). */
const grantsOf = (grants: Record<string, Grant>) => vi.fn((name: string): Grant => grants[name] ?? null);

afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

describe("makeClax: the namespaces before availability is known", () => {
  it("are frozen and structural from the first synchronous run, and resolve nothing until asked", () => {
    const resolve = grantsOf({ db: { ns: fakeDb("1"), version: "1.0" } });
    const clax = makeClax(resolve, noChange, "clax@1.0") as Clax;
    expect(Object.isFrozen(clax)).toBe(true);
    expect(clax.contract).toBe("clax@1.0");
    for (const name of Object.keys(NAMESPACES)) {
      expect(clax[name], name).toBeDefined();
      expect(Object.isFrozen(clax[name]), name).toBe(true);
      expect(ns(clax, name).version, name).toBeNull();
    }
    expect(Object.keys(clax.db as object).sort()).toEqual(["artifact", "available", "collection", "doc", "onAvailable", "version"]);
    expect(typeof clax.sample).toBe("function");
    expect(typeof ns(clax, "sample").json).toBe("function");
    expect(resolve).not.toHaveBeenCalled();
  });

  it("have no claude.ai-only names", () => {
    const clax = makeClax(() => null, noChange, "clax@1.0") as Clax;
    for (const name of ["files", "mcp", "self", "use"]) expect(clax[name], name).toBeUndefined();
  });

  it("answer available never in the first synchronous run, memoised, and never reject", async () => {
    const resolve = vi.fn((): Grant => { throw new Error("the part did not load"); });
    const clax = makeClax(resolve, noChange, "clax@1.0") as Clax;
    let settled = false;
    const p = ns(clax, "db").available;
    void p.then(() => { settled = true; });
    expect(resolve).not.toHaveBeenCalled();
    expect(settled).toBe(false);
    expect(ns(clax, "db").available).toBe(p);
    await expect(p).resolves.toBe(false);
    expect(resolve).toHaveBeenCalledTimes(1);
  });
});

describe("makeClax: a granted capability", () => {
  it("resolves available true, takes the grant's version, and calls through the granted namespace", async () => {
    const resolve = grantsOf({ db: { ns: fakeDb("1"), version: "1.0" } });
    const clax = makeClax(resolve, noChange, "clax@1.0") as Clax;
    expect(await ns(clax, "db").available).toBe(true);
    expect(ns(clax, "db").version).toBe("1.0");
    await expect((ns(clax, "db").collection("t") as unknown as Ns).get()).resolves.toEqual({ path: "t", filters: [], tag: "1" });
    expect(resolve.mock.calls.map(c => c[0])).toEqual(["db"]);
  });

  it("serves each capability at its own major (two majors in one page)", async () => {
    const table: Namespaces = { ...NAMESPACES, db: { ...NAMESPACES.db, 2: { members: ["collection", "query"], sync: ["collection", "where", "onSnapshot"] } } };
    const db2 = { collection: (path: string) => ({ get: async () => ({ path, tag: "2" }) }), query: async (q: string) => `v2 ${q}` };
    const clax = makeClax(grantsOf({ db: { ns: db2, version: "2.0" }, room: { ns: fakeRoom(), version: "1.0" } }), noChange, "clax@1.0", table) as Clax;
    // The page-facing namespace carries every served major's members.
    expect(Object.keys(clax.db as object)).toEqual(expect.arrayContaining(["doc", "collection", "artifact", "query"]));
    expect([await ns(clax, "db").available, await ns(clax, "room").available]).toEqual([true, true]);
    expect([ns(clax, "db").version, ns(clax, "room").version]).toEqual(["2.0", "1.0"]);
    await expect(ns(clax, "db").query("q")).resolves.toBe("v2 q");
    await expect((ns(clax, "db").collection("t") as unknown as Ns).get()).resolves.toEqual({ path: "t", tag: "2" });
    await expect(ns(clax, "room").emit("hi")).resolves.toBe("emitted hi");
    // A member 2.0 lacks fails `not_in_version`, synchronous or not.
    await expect((ns(clax, "db").doc("t/1") as unknown as Ns).get()).rejects.toMatchObject({ name: "HostError", code: "not_in_version", retryable: false });
    const failed: unknown[] = [];
    expect(() => (ns(clax, "db").artifact("7q3k9mzx2b4t") as unknown as Ns).collection("t")).not.toThrow();
    ((ns(clax, "db").doc("t/1") as unknown as Ns).onSnapshot as Fn)(() => {}, (e: unknown) => failed.push(e));
    await expect.poll(() => failed).toEqual([expect.objectContaining({ name: "HostError", code: "not_in_version" })]);
  });

  it("rejects a HostError where the namespace rejects a plain {code, message} (sample's failures)", async () => {
    const sample = Object.assign(async () => { throw { code: "rate_limited", message: "slow down", text: "so far" }; }, { json: async () => ({}), limits: async () => ({}) });
    const clax = makeClax(grantsOf({ sample: { ns: sample, version: "1.0" } }), noChange, "clax@1.0") as Clax;
    const failure = () => ((ns(clax, "sample") as unknown as Fn)("hi") as Promise<unknown>).then(() => null, (x: unknown) => x);
    // Before the grant is known, and after.
    const [before, after] = [await failure(), await failure()];
    for (const e of [before, after]) {
      expect(e).toBeInstanceOf(Error);
      expect(e).toMatchObject({ name: "HostError", code: "rate_limited", message: "slow down", text: "so far", retryable: false });
    }
  });

  it("is unavailable when granted at a major this bridge has no entry for", async () => {
    const clax = makeClax(grantsOf({ db: { ns: fakeDb("3"), version: "3.0" } }), noChange, "clax@1.0") as Clax;
    expect(await ns(clax, "db").available).toBe(false);
    expect(ns(clax, "db").version).toBeNull();
    await expect((ns(clax, "db").collection("t") as unknown as Ns).get()).rejects.toMatchObject(notGranted);
  });
});

describe("makeClax: a capability this view cannot run", () => {
  it("resolves available false and rejects every call with a HostError not_granted", async () => {
    const clax = makeClax(grantsOf({}), noChange, "clax@1.0") as Clax;
    expect(await ns(clax, "net").available).toBe(false);
    const e = await (ns(clax, "net").fetch("x") as Promise<unknown>).then(() => null, (x: unknown) => x);
    expect(e).toBeInstanceOf(Error);
    expect(e).toMatchObject(notGranted);
    await expect((ns(clax, "sample") as unknown as Fn)("hi")).rejects.toMatchObject(notGranted);
  });

  it("is unavailable after the host's 10 s without an answer", async () => {
    vi.useFakeTimers();
    // A framed page whose shell never welcomes it: the request queues unanswered.
    const o: UseContext = { rpc: new Rpc(() => {}), sample: async () => { throw new Error("unused"); }, env: { ctx: commentsContext, clip: () => import("../src/parts/clip") } };
    const clax = makeClax(name => resolveUse(name, o), noChange, "clax@1.0") as Clax;
    let answer: boolean | undefined;
    void ns(clax, "net").available.then(a => { answer = a; });
    await vi.advanceTimersByTimeAsync(USE_TIMEOUT_MS - 1);
    expect(answer).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(answer).toBe(false);
  });
});

describe("makeClax: synchronous members before availability is known", () => {
  it("return their handle or unsubscribe at once, and attach once the capability is available", async () => {
    const log: string[] = [];
    const clax = makeClax(grantsOf({ db: { ns: fakeDb("1", log), version: "1.0" }, room: { ns: fakeRoom(log), version: "1.0" } }), noChange, "clax@1.0") as Clax;
    const snaps: unknown[] = [];
    const heard: unknown[] = [];
    const query = (ns(clax, "db").collection("t") as unknown as Ns).where("done", "==", false) as unknown as Ns;
    const offDb = query.onSnapshot((s: unknown) => snaps.push(s)) as () => void;
    const offRoom = ns(clax, "room").on("hello", (m: unknown) => heard.push(m)) as () => void;
    const never = ns(clax, "room").on("never", () => { heard.push("never"); }) as () => void;
    never();
    expect([typeof offDb, typeof offRoom]).toEqual(["function", "function"]);
    expect([ns(clax, "room").peers(), ns(clax, "room").connected()]).toEqual([[], false]);
    expect(snaps).toEqual([]);
    await ns(clax, "room").available;
    await expect.poll(() => snaps).toEqual([{ path: "t", filters: ["done==false"], tag: "1" }]);
    expect(heard).toEqual([{ topic: "hello" }]);
    offDb();
    offRoom();
    expect(log).toEqual(["sub t", "on hello", "unsub t", "off hello"]);
    // Once available, the namespace's own members answer.
    expect([ns(clax, "room").peers(), ns(clax, "room").connected()]).toEqual([[{ peer: "p1" }], true]);
  });

  it("give a db reference its path and ID at once, the same ID once available", async () => {
    const clax = makeClax(grantsOf({ db: { ns: fakeDb("1"), version: "1.0" } }), noChange, "clax@1.0") as Clax;
    const fresh = (ns(clax, "db").collection("t") as unknown as Ns).doc() as unknown as Ns;
    expect(fresh.path).toMatch(/^t\/[A-Za-z0-9]{20}$/);
    expect(fresh.id).toBe((fresh.path as unknown as string).slice(2));
    const named = ns(clax, "db").doc("t/1") as unknown as Ns;
    expect([named.path, named.id]).toEqual(["t/1", "1"]);
    // A handle is no thenable: awaiting one does not hang.
    expect((named as unknown as { then?: unknown }).then).toBeUndefined();
    await expect(fresh.get()).resolves.toEqual({ path: fresh.path, tag: "1" });
  });

  it("deliver not_granted to a subscription's error callback where it has one, else nothing, and never throw", async () => {
    const clax = makeClax(grantsOf({}), noChange, "clax@1.0") as Clax;
    const errors: unknown[] = [];
    const next = vi.fn();
    const off = ((ns(clax, "db").collection("t") as unknown as Ns).onSnapshot as Fn)(next, (e: unknown) => errors.push(e));
    const handler = vi.fn();
    const offRoom = ns(clax, "room").on("hello", handler);
    const watchErrors: unknown[] = [];
    const offWatch = ns(clax, "location").watch(() => {}, { onError: (e: unknown) => watchErrors.push(e) });
    expect([typeof off, typeof offRoom, typeof offWatch]).toEqual(["function", "function", "function"]);
    expect(await ns(clax, "db").available).toBe(false);
    await expect.poll(() => errors).toEqual([expect.objectContaining(notGranted)]);
    await expect.poll(() => watchErrors).toEqual([expect.objectContaining(notGranted)]);
    expect(next).not.toHaveBeenCalled();
    expect(await ns(clax, "room").available).toBe(false);
    expect(handler).not.toHaveBeenCalled();
    expect(() => (offRoom as () => void)()).not.toThrow();
  });
});

describe("makeClax: changes of availability", () => {
  it("are reported to onAvailable; a revoked capability refuses, and an approved one resolves again", async () => {
    let report: (name: string, available: boolean) => void = () => {};
    const resolve = grantsOf({ db: { ns: fakeDb("1"), version: "1.0" } });
    const clax = makeClax(resolve, l => { report = l; }, "clax@1.0") as Clax;
    const seen: boolean[] = [];
    const stop = ns(clax, "db").onAvailable(a => seen.push(a));
    expect(await ns(clax, "db").available).toBe(true);
    expect(seen).toEqual([]);
    report("db", false);
    expect(seen).toEqual([false]);
    expect(await ns(clax, "db").available).toBe(false);
    await expect((ns(clax, "db").collection("t") as unknown as Ns).get()).rejects.toMatchObject(notGranted);
    report("db", true);
    expect(await ns(clax, "db").available).toBe(true);
    await expect.poll(() => seen).toEqual([false, true]);
    expect(resolve).toHaveBeenCalledTimes(2);
    stop();
    report("db", false);
    expect(seen).toEqual([false, true]);
    report("nonsense", true);
  });
});

describe("the bridge's error", () => {
  it("is a HostError, retryable only for a failure on the way", () => {
    expect(new CapabilityError("not_granted", "no")).toMatchObject({ name: "HostError", code: "not_granted", retryable: false });
    expect(new CapabilityError("unavailable", "down")).toMatchObject({ name: "HostError", retryable: true });
    expect(new CapabilityError("upstream_error", "x", { retryable: true })).toMatchObject({ retryable: true });
  });
});

describe("installGlobals", () => {
  const claude = Object.freeze({ use: async () => null, assetUrl: (id: unknown) => String(id) });

  it("installs window.clax frozen and fixed, and window.claude only when given one", () => {
    const clax = makeClax(() => null, noChange, "clax@1.0");
    const page: Record<string, unknown> = {};
    installGlobals(page, clax, null);
    expect(page.clax).toBe(clax);
    expect("claude" in page).toBe(false);
    expect(() => { page.clax = {}; }).toThrow();
    const legacy: Record<string, unknown> = {};
    installGlobals(legacy, clax, claude);
    expect(legacy.clax).toBe(clax);
    expect(typeof (legacy.claude as typeof claude).use).toBe("function");
  });

  it("leaves a page's own window.clax in place with a warning, and still installs window.claude", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const mine = { mine: true };
    const page: Record<string, unknown> = {};
    Object.defineProperty(page, "clax", { value: mine, configurable: false, writable: false });
    installGlobals(page, makeClax(() => null, noChange, "clax@1.0"), claude);
    expect(page.clax).toBe(mine);
    expect(warn).toHaveBeenCalledWith("clax: could not install window.clax", expect.anything());
    expect(page.claude).toBe(claude);
  });
});

describe("parseContract", () => {
  it("reads clax@<major>.<minor>, and every other value as legacy", () => {
    expect(parseContract("clax@1.0")).toEqual({ family: "clax", major: 1, minor: 0 });
    expect(parseContract("clax@1.12")).toEqual({ family: "clax", major: 1, minor: 12 });
    for (const v of ["0.3.0", "0.2.61", "", "clax@01.0", "clax@1", "clax@1.0.0", "Clax@1.0"]) expect(parseContract(v), v).toEqual({ family: "legacy" });
  });
});
