import { afterEach, describe, expect, it, vi } from "vitest";
import { type Clax, type Grant, installGlobals, makeClax } from "../src/clax";
import { TRANSLATE, claudePolyfill, installClaudePolyfill } from "../src/polyfill-claude";

type Fn = (...args: unknown[]) => unknown;
type Ns = Record<string, Fn> & { available: Promise<boolean>; onAvailable(cb: (a: boolean) => void): () => void };
const notGranted = { name: "HostError", code: "not_granted", retryable: false };

/** A stand-in for `db` 1.x's namespace. */
const fakeDb = () => ({
  doc: (path: string) => ({ path, get: async () => ({ path }) }),
  collection: (path: string) => ({ path }),
  artifact: () => ({}),
});
const artifactNs = { publish: async () => "published", edit: async () => "edited", sync: async () => "synced" };

/** window.clax granting `grants` (absent: refused), with the host's change
 * feed in the hands of the test: `report(name, available)`. */
function harness(grants: Record<string, Grant>) {
  let listener: (name: string, available: boolean) => void = () => {};
  const resolve = vi.fn((name: string): Grant => grants[name] ?? null);
  const clax = makeClax(resolve, l => { listener = l; }, "clax@1.0");
  return { clax, resolve, report: (name: string, available: boolean) => listener(name, available) };
}

afterEach(() => { vi.restoreAllMocks(); });

describe("window.claude over window.clax", () => {
  it("resolves window.clax's own namespace for an available capability, and null for an unavailable one", async () => {
    const { clax } = harness({ db: { ns: fakeDb(), version: "1.0" } });
    const claude = claudePolyfill(clax);
    expect(Object.keys(claude)).toEqual(["use", "assetUrl"]);
    expect(Object.isFrozen(claude)).toBe(true);
    expect(await claude.use("db")).toBe(clax.db);
    expect(await claude.use("room")).toBeNull();
    expect(claude.assetUrl("01J9ZZZZZZZZZZZZZZZZZZZZZZ")).toBe(clax.assetUrl("01J9ZZZZZZZZZZZZZZZZZZZZZZ"));
  });

  it("never resolves during the page's synchronous run, memoises one promise per name, and never rejects", async () => {
    const { clax, resolve } = harness({ db: { ns: fakeDb(), version: "1.0" } });
    const claude = claudePolyfill(clax);
    let resolved = false;
    const p = claude.use("db");
    void p.then(() => { resolved = true; });
    expect(resolved).toBe(false);
    expect(resolve).not.toHaveBeenCalled();
    expect(claude.use("db")).toBe(p);
    expect(await p).toBe(clax.db);
    expect(claude.use("db")).toBe(p);
    expect(resolve).toHaveBeenCalledTimes(1);
    // A grant that fails resolves null, as a refused one.
    const failing = claudePolyfill(makeClax(async () => { throw new Error("no part"); }, () => {}, "clax@1.0"));
    await expect(failing.use("db")).resolves.toBeNull();
    for (const odd of [42, undefined, "contract", "assetUrl", "toString", "__proto__", "constructor"]) {
      await expect(claude.use(odd as unknown as string), String(odd)).resolves.toBeNull();
    }
  });

  it("maps the names only claude.ai's contract has: self is artifact, files and mcp are never served", async () => {
    const { clax } = harness({ artifact: { ns: artifactNs, version: "1.0" } });
    const claude = claudePolyfill(clax);
    expect(clax.files).toBeUndefined();
    expect(clax.mcp).toBeUndefined();
    expect(clax.self).toBeUndefined();
    const self = (await claude.use("self")) as Record<string, Fn>;
    expect(self).toBe(await claude.use("artifact"));
    expect(claude.use("self")).toBe(claude.use("artifact"));
    expect(Object.keys(self).sort()).toEqual(Object.keys(clax.artifact as object).sort());
    await expect(self.publish("<!doctype html>")).resolves.toBe("published");
    for (const name of ["files", "mcp", "nope"]) await expect(claude.use(name), name).resolves.toBeNull();
    expect(claude.use("nope")).toBe(claude.use("nope"));
    expect(Object.keys(TRANSLATE).sort()).toEqual(["artifact", "files", "mcp", "sample", "self"]);
    // An unavailable artifact is unavailable by either name.
    await expect(claudePolyfill(harness({}).clax).use("self")).resolves.toBeNull();
  });

  it("gives a legacy page's own publish, refused contract_required, the invalid_content 0.3.0 has, and keeps every other failure", async () => {
    const refusal = { code: "contract_required", message: "this publish would make a version with no root contract" };
    let fail: unknown = refusal;
    const ns = { ...artifactNs, publish: async () => { throw fail; } };
    const { clax } = harness({ artifact: { ns, version: "1.0" } });
    const claude = claudePolyfill(clax);
    for (const name of ["self", "artifact"]) {
      const a = (await claude.use(name)) as Record<string, Fn>;
      fail = refusal;
      await expect(a.publish("<!doctype html>"), name).rejects.toMatchObject({ name: "HostError", code: "invalid_content", message: refusal.message, retryable: false });
      fail = { code: "conflict", message: "newer", live: "4" };
      await expect(a.publish("<!doctype html>"), name).rejects.toMatchObject({ name: "HostError", code: "conflict", live: "4" });
    }
    // window.clax's own artifact keeps the code its contract has.
    fail = refusal;
    await expect((clax.artifact as Record<string, Fn>).publish("<!doctype html>")).rejects.toMatchObject({ code: "contract_required" });
  });

  it("keeps sample's own failures the plain {code, message, text} objects they were, where window.clax's are HostErrors", async () => {
    const failure = { code: "upstream_error", message: "down", text: "partial" };
    const sampleNs = Object.assign(async () => { throw failure; }, { json: async () => { throw failure; }, limits: async () => ({ maxTokens: 1 }) });
    const { clax } = harness({ sample: { ns: sampleNs, version: "1.0" } });
    const claude = claudePolyfill(clax);
    const sample = (await claude.use("sample")) as Fn & Record<string, Fn>;
    expect(claude.use("sample")).toBe(claude.use("sample"));
    expect(typeof sample).toBe("function");
    expect(Object.isFrozen(sample)).toBe(true);
    expect(Object.keys(sample).sort()).toEqual(["json", "limits"]);
    for (const call of [() => sample("hi"), () => sample.json("hi")]) {
      const e = await (call() as Promise<unknown>).catch((x: unknown) => x);
      expect(e).toBe(failure);
      expect(e instanceof Error).toBe(false);
      expect(Object.keys(e as object)).toEqual(["code", "message", "text"]);
    }
    await expect(sample.limits()).resolves.toEqual({ maxTokens: 1 });
    await expect((clax.sample as Fn)("hi")).rejects.toMatchObject({ name: "HostError", code: "upstream_error", retryable: true, text: "partial" });
    expect(await (clax.sample as Ns).available).toBe(true);
    // Unavailable, it resolves null.
    await expect(claudePolyfill(harness({}).clax).use("sample")).resolves.toBeNull();
  });

  it("hears a revocation: onAvailable(false) fires, the next call is refused, and use() then resolves null", async () => {
    const { clax, report } = harness({ db: { ns: fakeDb(), version: "1.0" } });
    const claude = claudePolyfill(clax);
    const db = clax.db as Ns;
    expect(await claude.use("db")).toBe(clax.db);
    await expect((db.doc("notes/a") as unknown as { get(): Promise<unknown> }).get()).resolves.toEqual({ path: "notes/a" });
    const heard: boolean[] = [];
    db.onAvailable(a => { heard.push(a); });
    report("db", false);
    expect(heard).toEqual([false]);
    await expect((db.doc("notes/a") as unknown as { get(): Promise<unknown> }).get()).rejects.toMatchObject(notGranted);
    await expect(claude.use("db")).resolves.toBeNull();
    // An approval landing again: once window.clax has heard it, use() resolves the namespace.
    report("db", true);
    expect(await db.available).toBe(true);
    expect(heard).toEqual([false, true]);
    expect(await claude.use("db")).toBe(clax.db);
  });
});

describe("installClaudePolyfill", () => {
  it("installs window.claude read-only and non-configurable", async () => {
    const { clax } = harness({ db: { ns: fakeDb(), version: "1.0" } });
    const page = {} as Record<string, unknown>;
    installClaudePolyfill(clax, page as unknown as Window);
    expect(Object.getOwnPropertyDescriptor(page, "claude")).toMatchObject({ writable: false, configurable: false, enumerable: true });
    expect(() => { page.claude = {}; }).toThrow();
    expect(await (page.claude as { use(n: string): Promise<unknown> }).use("db")).toBe(clax.db);
  });

  it("works over the bridge's window.clax on a page that defined its own", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const { clax } = harness({ db: { ns: fakeDb(), version: "1.0" } });
    const mine = Object.freeze({ mine: true });
    const page = {} as Record<string, unknown>;
    Object.defineProperty(page, "clax", { value: mine, configurable: false, writable: false });
    installGlobals(page, clax);
    installClaudePolyfill(clax, page as unknown as Window);
    expect(page.clax).toBe(mine);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledWith("clax: could not install window.clax", expect.anything());
    expect(await (page.claude as { use(n: string): Promise<unknown> }).use("db")).toBe(clax.db);
  });

  it("leaves a page's own non-configurable window.claude in place, with one warning", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const mine = Object.freeze({ mine: true });
    const page = {} as Record<string, unknown>;
    Object.defineProperty(page, "claude", { value: mine, configurable: false, writable: false });
    expect(() => installClaudePolyfill(harness({}).clax as Clax, page as unknown as Window)).not.toThrow();
    expect(page.claude).toBe(mine);
    expect(warn).toHaveBeenCalledTimes(1);
    expect(warn).toHaveBeenCalledWith("clax: could not install window.claude", expect.anything());
  });
});
