// The library runtime's conformance fixture (crates/clax-pack/conformance/
// page, whose packs and module texts crates/clax-pack's tests hold to its
// checks and its page module), run through the page's runtime: each case's
// library call, made by pack/run.ts with the module the site serves (the
// fixture's `module`, made of its `lib.js` and any other `modules`) over
// the site's document routes in memory (fake-site.ts) through the page's
// own client (origin-client.ts), ends as the fixture says, its inner calls
// reach the site as it says, and its documents end as it says. The
// constants the page's runtime repeats are the fixture's. A case's `fail`
// is the inner operation the site does not answer (a 503).
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { originClient } from "../src/caps/origin-client";
import { MAX_QUERY_PAGE, MAX_UNLIMITED_QUERY_BYTES, libraryDocs } from "../src/pack/docs";
import { LIBRARY } from "../src/pack/library";
import { MAX_BATCH, MAX_DOC_BYTES, MAX_DOC_DEPTH, MAX_PATH_BYTES, MAX_SEGMENTS, MAX_SEGMENT_BYTES } from "../src/pack/rules";
import { CORE_CODES, type Descriptor, type Lib, MAX_CALLS, MAX_CALL_ARGS_BYTES, MAX_RESULT_BYTES, MESSAGE_BYTES, type Trace, runCall } from "../src/pack/run";
import { VALUE_DEPTH } from "../src/pack/values";
import { FakeSite } from "./fake-site";

const dir = join(process.cwd(), "../crates/clax-pack/conformance/page/");
const read = (name: string) => JSON.parse(readFileSync(join(dir, `${name}.json`), "utf8"));

/** A pack of the fixture: its `modules` (other than `lib.js`, by path) and
 * `lines` (the descriptor's `modules`) when its library has more than
 * `lib.js`. */
type Pack = {
  needs: { read?: string[]; write?: string[] };
  deps?: Record<string, string[]>;
  surface: string;
  lib: string;
  modules?: Record<string, string>;
  lines?: Descriptor["modules"];
  manifest: Descriptor["surface"];
  module: string;
};
type Case = {
  name: string;
  pack: string;
  rules?: unknown;
  self_prefixes?: string[];
  documents: Record<string, Record<string, Record<string, unknown>>>;
  call: { op: string; args: unknown[] };
  expect: { value?: unknown; code?: string; nested?: number; message_bytes?: number; entry?: { op: number; path: string } | null };
  fail?: "db.get" | "db.batch";
  inner: Trace;
  after?: Record<string, Record<string, Record<string, unknown>>>;
};

/** The module text as the page would import it: its default export. The
 * declarations after it (a pack's other modules) are hoisted beside it. */
function libOf(module: string): Lib {
  const prefix = "export default ";
  expect(module.startsWith(prefix)).toBe(true);
  // The module is strict, as module code is.
  return new Function(`"use strict"; const lib = ${module.slice(prefix.length)};\nreturn lib;`)() as Lib;
}

/** The number of lines of `text`, a final newline ending its last. */
const lineCount = (text: string) => text.split("\n").length - (text.endsWith("\n") ? 1 : 0);

/** The pack descriptor the site gives for `name`
 * (`GET /_clax/api/packs/<name>`, the Pack API reference, 7.3). */
function descriptor(name: string, p: Pack, selfPrefixes: string[]): Descriptor {
  const library = (p.manifest.operations ?? []).flatMap(o => ("name" in o ? [o.name] : []));
  return {
    name, clax_pack: "1.0", hash: `sha256:${name}`,
    needs: { db: { read: p.needs.read ?? [], write: p.needs.write ?? [] }, packs: p.deps ?? {} },
    surface: p.manifest, library, self_prefixes: selfPrefixes, module: `packs/${name}/lib.mjs?version=1&sha256=${"0".repeat(64)}`,
    modules: p.lines ?? [{ path: "lib.js", line: 1, lines: lineCount(p.lib) }],
  };
}

const nested = (n: number) => {
  let v: unknown = {};
  for (let i = 1; i < n; i++) v = { n: v };
  return v;
};

/** `v` without its words and what a check of values does not read. */
function shape(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(shape);
  if (typeof v !== "object" || v === null) return v;
  return Object.fromEntries(Object.entries(v).filter(([k]) => !["description", "access", "throws", "rules", "clax_surface"].includes(k)).map(([k, x]) => [k, shape(x)]));
}

describe("the page runs a library as the library runtime says", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it("repeats the constants of the fixture", () => {
    const c = read("constants");
    expect({
      max_calls: MAX_CALLS, max_result_bytes: MAX_RESULT_BYTES, max_call_args_bytes: MAX_CALL_ARGS_BYTES, message_bytes: MESSAGE_BYTES,
      max_batch: MAX_BATCH, max_query_page: MAX_QUERY_PAGE, max_unlimited_query_bytes: MAX_UNLIMITED_QUERY_BYTES,
      max_doc_bytes: MAX_DOC_BYTES, max_doc_depth: MAX_DOC_DEPTH, max_path_bytes: MAX_PATH_BYTES, max_segments: MAX_SEGMENTS,
      max_segment_bytes: MAX_SEGMENT_BYTES, value_depth: VALUE_DEPTH, core_codes: CORE_CODES,
    }).toEqual(Object.fromEntries(Object.entries(c).filter(([k]) => k !== "library")));
    // The declaration of a library's `clax` the page checks inner calls against.
    expect(shape(LIBRARY)).toEqual(shape(c.library));
  });

  // Every fixture file but the constants, so a file added to it is run.
  const files = readdirSync(dir).filter(f => f.endsWith(".json") && f !== "constants.json").map(f => f.slice(0, -".json".length)).sort();

  it("has the fixture's files", () => {
    expect(files).toEqual(expect.arrayContaining(["deps", "engine", "needs", "one_write", "pins", "settle", "values"]));
  });

  for (const file of files) {
    const fixture = read(file) as { packs: Record<string, Pack>; cases: Case[] };
    it.each(fixture.cases.map(c => [c.name, c] as const))(`${file}: %s`, async (_name, c) => {
      const p = fixture.packs[c.pack];
      const site = new FakeSite(c.documents);
      site.install();
      if (c.fail) {
        const answer = globalThis.fetch;
        vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
          const path = new URL(url).pathname;
          const hit = c.fail === "db.batch" ? path.endsWith("/docs:batch") : (init.method ?? "GET") === "GET" && path.startsWith("/_clax/api/docs/");
          return hit ? new Response("", { status: 503 }) : answer(url, init);
        }));
      }
      const d = descriptor(c.pack, p, c.self_prefixes ?? ["data/users"]);
      // Every pack of the file, as the same version of a clax carries them.
      const tree = new Map(Object.entries(fixture.packs).map(([n, q]) => [n, { d: descriptor(n, q, ["data/users"]), lib: libOf(q.module) }]));
      const trace: Trace = [];
      const client = originClient(new URL("http://7q3k9mzx2b4t.localhost:7480"));
      let got: { value?: unknown; code?: string; message_bytes?: number; entry?: { op: number; path: string } | null };
      try {
        got = { value: await runCall(d, libOf(p.module), libraryDocs(client), c.call.op, c.call.args, trace, tree) };
      } catch (e) {
        const x = e as { code?: string; op?: number; path?: string };
        got = { code: x.code };
        if (c.expect.message_bytes !== undefined) got.message_bytes = new TextEncoder().encode((e as Error).message).length;
        if ("entry" in c.expect) got.entry = x.op === undefined ? null : { op: x.op, path: x.path! };
      }
      expect(got).toEqual(c.expect.nested === undefined ? c.expect : { value: nested(c.expect.nested) });
      expect(trace).toEqual(c.inner);
      // A store holding no document compares as the empty seed.
      const nonEmpty = (s: Record<string, Record<string, unknown>>) => Object.fromEntries(Object.entries(s).filter(([, docs]) => Object.keys(docs).length));
      expect(nonEmpty(site.dump())).toEqual(nonEmpty(c.after ?? c.documents));
    });
  }
});
