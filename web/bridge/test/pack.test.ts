// `clax.pack(name)`'s part (parts/pack.ts, pack/run.ts): the site's
// description of a pack at the page's version and its library's module,
// each call with its own `clax`, pinned all-or-nothing batches sent
// without last-writer-wins, the codes a call rejects with, and null for a
// pack the page cannot have.
import { afterEach, describe, expect, it, vi } from "vitest";
import { siteOf } from "../src/caps/origin";
import { originClient } from "../src/caps/origin-client";
import type { Descriptor, Lib } from "../src/pack/run";
import { packFor } from "../src/parts/pack";
import { FakeSite } from "./fake-site";

/** A page module, as the site serves one of a `lib.js` alone (lines 1 to
 * 14 are `lib.js`'s; the rest the site wrote): a module-level counter, a
 * move pinned to the versions read, a library that makes two batches, and
 * one that throws an error whose stack it is given. */
const MODULE = `export default async function (clax) { let calls = 0;
       async function count() { return ++calls; }
       async function move(id, to) {
  const card = await clax.db.get("cards", id);
  if (card === null) throw clax.error("not_found", "there is no card " + id);
  await clax.db.batch([{ op: "update", collection: "cards", id, data: { column: to }, if_version: card.version }]);
  return { id, column: to };
}
       async function twice() {
  await clax.db.batch([{ op: "set", collection: "cards", id: "n1", data: {} }]);
  try { await clax.db.batch([{ op: "set", collection: "cards", id: "n2", data: {} }]); } catch (e) { return e.code; }
}
       async function create(id) { return clax.db.batch([{ op: "set", collection: "cards", id, data: { t: 1 } }]); }
       async function boom(stack) { const e = new TypeError("card.title is not a function"); e.stack = stack; throw e; }

switch (arguments[1]) { case "boom": return await boom(...arguments[2]); case "count": return await count(...arguments[2]); case "create": return await create(...arguments[2]); case "move": return await move(...arguments[2]); case "twice": return await twice(...arguments[2]); }
throw new TypeError("no library operation " + arguments[1]);
}
`;

const lib = new Function(`"use strict"; return (${MODULE.slice("export default ".length)});`)() as Lib;

const S = { type: "string" };
const DESCRIPTOR: Descriptor = {
  name: "t", clax_pack: "1.0", hash: "sha256:t1",
  needs: { db: { read: ["cards"], write: ["cards"] }, packs: {} },
  surface: {
    name: "t",
    operations: [
      { name: "count", params: [], result: { type: "integer" } },
      { name: "move", throws: ["not_found"], params: [{ name: "id", schema: S }, { name: "to", schema: S }], result: {} },
      { name: "twice", params: [], result: {} },
      { name: "create", params: [{ name: "id", schema: S }], result: {} },
      { name: "pick", params: [], result: S },
      { name: "boom", params: [{ name: "stack", schema: S }], result: {} },
    ],
  },
  library: ["count", "move", "twice", "create", "boom"],
  self_prefixes: ["data/users"],
  module: `packs/t/lib.mjs?version=2&sha256=${"a".repeat(64)}`,
  modules: [{ path: "lib.js", line: 1, lines: 14 }],
};

type Ns = Record<string, (...a: unknown[]) => Promise<unknown>>;

/** The site, seeded with card c1 in Backlog, describing `t` at version 2. */
function setUp(described: (name: string, version: number) => unknown = (n, v) => (n === "t" && v === 2 ? DESCRIPTOR : null)) {
  const site = new FakeSite({ cards: { c1: { title: "Spec", column: "Backlog" } } });
  site.describe = described;
  site.install();
  const imported: string[] = [];
  const importer = async (url: string) => { imported.push(url); return { default: lib }; };
  const s = siteOf(originClient(new URL(location.origin)));
  return { site, imported, load: (name: unknown, version = 2) => packFor(name, s, version, importer) as Promise<Ns | null> };
}

describe("a pack in the page", () => {
  afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it("is null for a name that is no pack of the version, a version that is none, and a module that does not load", async () => {
    const { load, site } = setUp();
    expect(await load("nope")).toBeNull();
    expect(await load("t", 3)).toBeNull();
    expect(await load("t", 0)).toBeNull();
    expect(await load(7)).toBeNull();
    expect(site.requests).toEqual(["GET /_clax/api/packs/nope?version=2", "GET /_clax/api/packs/t?version=3"]);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const s = siteOf(originClient(new URL(location.origin)));
    expect(await packFor("t", s, 2, async () => { throw new Error("refused by the page's content policy"); })).toBeNull();
    expect(warn).toHaveBeenCalledOnce();
  });

  it("has one function per library operation, from the module of the page's version", async () => {
    const { load, imported } = setUp();
    const t = (await load("t"))!;
    expect(Object.isFrozen(t)).toBe(true);
    expect(Object.keys(t)).toEqual(["count", "move", "twice", "create", "boom"]);
    expect(imported).toEqual([`${location.origin}/_clax/api/packs/t/lib.mjs?version=2&sha256=${"a".repeat(64)}`]);
    // A module the site names anywhere else, or by no hash of its text, is not loaded.
    for (const module of ["packs/u/lib.mjs?version=2&sha256=" + "a".repeat(64), "packs/t/lib.mjs?version=2", "https://elsewhere.example/lib.mjs"]) {
      const other = setUp(() => ({ ...DESCRIPTOR, module }));
      expect(await other.load("t"), module).toBeNull();
      expect(other.imported).toEqual([]);
    }
    // A pack whose library answers nothing has no function and loads nothing.
    const bare = setUp(() => ({ ...DESCRIPTOR, library: [], module: null }));
    expect(Object.keys((await bare.load("t"))!)).toEqual([]);
    expect(bare.imported).toEqual([]);
  });

  it("runs the module's top level afresh for every call", async () => {
    const t = (await setUp().load("t"))!;
    expect([await t.count(), await t.count()]).toEqual([1, 1]);
  });

  it("writes one pinned batch, without last-writer-wins, and passes a conflict on", async () => {
    const { load, site } = setUp();
    const t = (await load("t"))!;
    const batches: unknown[] = [];
    site.onRequest = (method, path, body) => { if (path.endsWith("docs:batch")) batches.push(body); };
    expect(await t.move("c1", "Doing")).toEqual({ id: "c1", column: "Doing" });
    expect(batches).toEqual([{ writes: [{ op: "update", path: "cards/c1", data: { column: "Doing" }, if_version: 1 }] }]);
    expect(site.dump().cards.c1).toEqual({ title: "Spec", column: "Doing" });
    // Another tab's move lands between this call's read and its batch.
    site.onRequest = (method, path) => {
      if (!path.endsWith("docs:batch")) return;
      site.docs.set("cards/c1", { data: { title: "Spec", column: "Done" }, version: 9 });
      site.seq = 9;
    };
    await expect(t.move("c1", "Review")).rejects.toMatchObject({ name: "HostError", code: "conflict", retryable: true, op: 0, path: "cards/c1" });
    expect(site.dump().cards.c1).toEqual({ title: "Spec", column: "Done" });
    // An unpinned set creates, and is a conflict where the document exists.
    site.onRequest = () => {};
    await expect(t.create("c9")).resolves.toEqual([{ id: "c9", version: 10 }]);
    await expect(t.create("c9")).rejects.toMatchObject({ code: "conflict", op: 0, path: "cards/c9" });
  });

  it("refuses a second batch one_write, rejects with the codes a call ends with, and checks the arguments", async () => {
    const { load, site } = setUp();
    const t = (await load("t"))!;
    expect(await t.twice()).toBe("one_write");
    expect(site.requests.filter(r => r.includes("docs:batch"))).toHaveLength(1);
    await expect(t.move("nope", "Doing")).rejects.toMatchObject({ code: "not_found" });
    await expect(t.move("c1")).rejects.toMatchObject({ name: "HostError", code: "invalid_args", retryable: false });
    await expect(t.move("c1", 2)).rejects.toMatchObject({ code: "invalid_args" });
    await expect(t.count(1)).rejects.toMatchObject({ code: "invalid_args" });
  });

  it("ends unavailable when the site does not answer, and unknown_outcome when its batch was sent", async () => {
    const { load, site } = setUp();
    const t = (await load("t"))!;
    site.next = () => { throw new TypeError("the network is down"); };
    await expect(t.move("c1", "Doing")).rejects.toMatchObject({ name: "HostError", code: "unavailable", retryable: true });
    site.onRequest = (method, path) => { if (path.endsWith("docs:batch")) site.next = () => new Response("", { status: 502 }); };
    await expect(t.move("c1", "Doing")).rejects.toMatchObject({ name: "HostError", code: "unknown_outcome", retryable: false });
  });

  it("names the file and line of the pack an error was thrown at, when its stack names a line of the module", async () => {
    const url = `${location.origin}/_clax/api/packs/t/lib.mjs?version=2&sha256=${"a".repeat(64)}`;
    const failure = async (t: Ns, stack: string) => ((await t.boom(stack).catch((e: unknown) => e)) as Error);
    const t = (await setUp().load("t"))!;
    // A line of lib.js, in Chrome's form and in Firefox's.
    for (const stack of [`TypeError: card.title is not a function\n    at boom (${url}:5:9)\n    at ${url}:16:3`, `boom@${url}:5:9\n@${url}:16:3`]) {
      expect(await failure(t, stack)).toMatchObject({ name: "HostError", code: "provider_error", retryable: false, message: "t.boom failed at packs/t/lib.js:5: TypeError: card.title is not a function" });
    }
    // A line the site wrote, and a stack that names no line of the module.
    expect((await failure(t, `boom@${url}:16:3`)).message).toBe("t.boom failed in packs/t: TypeError: card.title is not a function");
    expect((await failure(t, "boom@https://elsewhere.example/lib.mjs:5:9")).message).toBe("t.boom failed in packs/t: TypeError: card.title is not a function");
    // A line of another module of the pack, as the descriptor places it.
    const more = (await setUp(() => ({ ...DESCRIPTOR, modules: [{ path: "lib.js", line: 1, lines: 14 }, { path: "rules/wip.js", line: 18, lines: 4 }] })).load("t"))!;
    expect((await failure(more, `boom@${url}:19:1`)).message).toBe("t.boom failed at packs/t/rules/wip.js:2: TypeError: card.title is not a function");
  });

  it("loads the packs a library calls from the same version, or is null", async () => {
    const dep = { ...DESCRIPTOR, name: "u", module: `packs/u/lib.mjs?version=2&sha256=${"b".repeat(64)}` };
    const { load, site, imported } = setUp((n, v) => (v !== 2 ? null : n === "t" ? { ...DESCRIPTOR, needs: { ...DESCRIPTOR.needs, packs: { u: ["count"] } } } : n === "u" ? dep : null));
    expect(await load("t")).not.toBeNull();
    expect(site.requests).toEqual(["GET /_clax/api/packs/t?version=2", "GET /_clax/api/packs/u?version=2"]);
    expect(imported).toHaveLength(2);
    const missing = setUp((n, v) => (v === 2 && n === "t" ? { ...DESCRIPTOR, needs: { ...DESCRIPTOR.needs, packs: { gone: ["x"] } } } : null));
    expect(await missing.load("t")).toBeNull();
  });
});
