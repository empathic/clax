import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { CAPABILITY_METHODS } from "../src/capabilities";
import { APPS_METHODS, EDIT_APPS_METHODS, HOME_METHODS, appNamespace } from "../src/caps/home";
import { ROOM_METHODS } from "../src/caps/room";
import { SAMPLE_METHODS } from "../src/caps/sample";
import { Rpc } from "../src/rpc";

/** A contract file (resolved from this file: under jsdom `import.meta.url` is
 * not a file URL) with its comments removed, so parentheses and braces in prose cannot confuse the scan. */
const contract = (file: string) =>
  readFileSync(resolve(__dirname, `../../contract/0.2.61/${file}.d.ts`), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");

/** Clax's additions (clax-extensions.d.ts), read the same way. */
const ext = readFileSync(resolve(__dirname, "../../contract/clax-extensions.d.ts"), "utf8")
  .replace(/\/\*[\s\S]*?\*\//g, "")
  .replace(/^\s*\/\/.*$/gm, "");

/** Function names declared in a `namespace` (`function name(`). */
const functions = (src: string) => [...new Set([...src.matchAll(/^\s*function (\w+)\(/gm)].map(m => m[1]))].sort();

/** Method names of the block that starts at `header` (`name(` at the block's first indent level). */
function members(src: string, header: string): string[] {
  const start = src.indexOf(header);
  expect(start, header).toBeGreaterThanOrEqual(0);
  let depth = 0;
  let i = src.indexOf("{", start);
  const begin = i;
  for (; i < src.length; i++) {
    if (src[i] === "{") depth++;
    else if (src[i] === "}" && --depth === 0) break;
  }
  const body = src.slice(begin + 1, i);
  const out = new Set<string>();
  let level = 0;
  for (const line of body.split("\n")) {
    const m = level === 0 ? line.match(/^\s*(?:readonly\s+)?(\w+)(?:<[^>]*>)?\(/) : null;
    if (m) out.add(m[1]);
    for (const ch of line) { if (ch === "{" || ch === "(") level++; else if (ch === "}" || ch === ")") level--; }
  }
  return [...out].sort();
}

describe("the namespace method lists match the 0.2.61 contract", () => {
  it.each([
    ["permissions", functions(contract("permissions"))],
    ["artifact", functions(contract("artifact"))],
    ["downloads", functions(contract("downloads"))],
    ["user", functions(contract("user"))],
    ["comments", [...new Set([...members(contract("comments"), "interface Comments {"), ...members(ext, "interface Comments {")])].sort()],
    ["assets", members(contract("assets"), "interface Assets {")],
    ["db", [...members(contract("db"), "type DB = {"), ...members(ext, "interface Db {")].sort()],
    ["net", members(ext, "interface Net {")],
    ["shell", members(ext, "interface Shell {")],
    ["location", members(ext, "interface Location {")],
  ] as const)("%s", (name, expected) => {
    expect([...CAPABILITY_METHODS[name]].sort()).toEqual(expected);
  });

  it("sample (its part's own list; the call itself is the namespace)", () => {
    // `function json<T = unknown>(` is generic, so the scan reads `function name<` too.
    const declared = [...new Set([...contract("sample").matchAll(/^\s*function (\w+)[<(]/gm)].map(m => m[1]))].filter(n => n !== "sample").sort();
    expect([...SAMPLE_METHODS].sort()).toEqual(declared);
  });

  it("home (the caps part's own list, and on)", () => {
    expect([...HOME_METHODS, "on"].sort()).toEqual(members(ext, "interface Home {"));
  });

  it("room (its part's own list)", () => {
    expect([...ROOM_METHODS].sort()).toEqual(functions(contract("room")));
  });

  it("apps and edit_apps (the caps part's own lists)", () => {
    expect([...APPS_METHODS, "on"].sort()).toEqual(members(ext, "interface Apps {"));
    expect([...EDIT_APPS_METHODS].sort()).toEqual(members(ext, "interface EditApps {"));
  });

  it("apps exposes list over RPC and local on(change, fn); edit_apps exposes read, publish, request", () => {
    const sent: unknown[] = [];
    const rpc = new Rpc(m => sent.push(m));
    rpc.connect();
    const apps = appNamespace("apps", rpc) as {
      list(): Promise<unknown>;
      on(name: string, fn: (data: unknown) => void): () => void;
    };
    const heard: unknown[] = [];
    const stop = apps.on("change", v => heard.push(v));
    rpc.accept({ type: "clax:event", ns: "apps", topic: "change", data: [{ id: "a1" }] });
    expect(heard).toEqual([[{ id: "a1" }]]);
    stop();
    rpc.accept({ type: "clax:event", ns: "apps", topic: "change", data: [{ id: "a2" }] });
    expect(heard).toHaveLength(1);
    void apps.list();
    expect(sent.at(-1)).toMatchObject({ type: "clax:call", ns: "apps", method: "list", args: [] });

    const editApps = appNamespace("edit_apps", rpc) as {
      read(id: string): Promise<unknown>;
      publish(id: string, opts: unknown): Promise<unknown>;
      request(id: string, opts: unknown): Promise<unknown>;
    };
    void editApps.read("a1");
    void editApps.publish("a1", { ifVersion: 1 });
    void editApps.request("a1", { prompt: "hi" });
    expect(sent.slice(-3)).toMatchObject([
      { ns: "edit_apps", method: "read", args: ["a1"] },
      { ns: "edit_apps", method: "publish", args: ["a1", { ifVersion: 1 }] },
      { ns: "edit_apps", method: "request", args: ["a1", { prompt: "hi" }] },
    ]);
    vi.restoreAllMocks();
  });
});
