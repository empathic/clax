import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { CAPABILITY_METHODS, PART_CAPABILITIES, SYNC_MEMBERS } from "../src/capabilities";
import { HOME_METHODS } from "../src/caps/home";
import { ROOM_METHODS } from "../src/caps/room";
import { SAMPLE_METHODS } from "../src/caps/sample";
import { RETRYABLE } from "../src/pack/run";

/** `web/contract`, resolved from this file: under jsdom `import.meta.url` is not a file URL. */
const CONTRACT_DIR = resolve(__dirname, "../../contract");

/** What the daemon serves (`web/contract/versions.json`): each name's versions. */
const versions: Record<string, string[]> = JSON.parse(readFileSync(resolve(CONTRACT_DIR, "versions.json"), "utf8"));

/** Capability `name`'s contract at version 1.0 with its comments removed, so
 * parentheses and braces in prose cannot confuse the scan. */
const contract = (name: string) =>
  readFileSync(resolve(CONTRACT_DIR, `${name}/1.0/${name}.d.ts`), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/^\s*\/\/.*$/gm, "");

/** Function names declared in a `namespace` (`function name(`). */
const functions = (src: string) => [...new Set([...src.matchAll(/^\s*function (\w+)\(/gm)].map(m => m[1]))].sort();

/** The body of the block that starts at `header`. */
function block(src: string, header: string): string {
  const start = src.indexOf(header);
  expect(start, header).toBeGreaterThanOrEqual(0);
  let depth = 0;
  let i = src.indexOf("{", start);
  const begin = i;
  for (; i < src.length; i++) {
    if (src[i] === "{") depth++;
    else if (src[i] === "}" && --depth === 0) break;
  }
  return src.slice(begin + 1, i);
}

/** The return type written after the parameter list that opens at `open` in `src`. */
function returns(src: string, open: number): string {
  let depth = 0;
  let i = open;
  for (; i < src.length; i++) {
    if (src[i] === "(") depth++;
    else if (src[i] === ")" && --depth === 0) break;
  }
  const rest = src.slice(i + 1).trimStart();
  return rest.startsWith(":") ? rest.slice(1).trimStart() : "";
}

/** Each method of the block that starts at `header` (`name(` at the block's first indent level), with its return type. */
function signatures(src: string, header: string): [string, string][] {
  const body = block(src, header);
  const out: [string, string][] = [];
  let level = 0;
  let at = 0;
  for (const line of body.split("\n")) {
    const m = level === 0 ? line.match(/^\s*(?:readonly\s+)?(\w+)(?:<[^>]*>)?\(/) : null;
    if (m) out.push([m[1], returns(body, at + m[0].length - 1)]);
    for (const ch of line) { if (ch === "{" || ch === "(") level++; else if (ch === "}" || ch === ")") level--; }
    at += line.length + 1;
  }
  return out;
}

/** Method names of the block that starts at `header`. */
const members = (src: string, header: string) => [...new Set(signatures(src, header).map(([n]) => n))].sort();

/** Each `function name(` in `src`, with its return type. */
const functionSignatures = (src: string): [string, string][] =>
  [...src.matchAll(/^\s*function (\w+)(?:<[^>]*>)?\(/gm)].map(m => [m[1], returns(src, m.index + m[0].length - 1)]);

/** The names among `sigs` whose return type is no promise. */
const syncOf = (sigs: [string, string][]) => [...new Set(sigs.filter(([, r]) => !r.startsWith("Promise<")).map(([n]) => n))].sort();

const METHOD_LISTS = [
  ["permissions", () => functions(contract("permissions"))],
  ["artifact", () => functions(contract("artifact"))],
  ["downloads", () => functions(contract("downloads"))],
  ["user", () => functions(contract("user"))],
  ["comments", () => members(contract("comments"), "interface Comments {")],
  ["assets", () => members(contract("assets"), "interface Assets {")],
  ["db", () => members(contract("db"), "type DB = {")],
  ["notify", () => members(contract("notify"), "interface Notify {")],
  ["share", () => members(contract("share"), "interface Share {")],
  ["file", () => members(contract("file"), "interface FilePicker {")],
  ["camera", () => members(contract("camera"), "interface Camera {")],
  ["location", () => members(contract("location"), "interface Location {")],
  ["net", () => members(contract("net"), "interface Net {")],
  ["shell", () => members(contract("shell"), "interface Shell {")],
] as const;

describe("the namespace method lists match the 1.0 contracts", () => {
  it.each(METHOD_LISTS)("%s", (name, declared) => {
    expect([...CAPABILITY_METHODS[name][1]].sort()).toEqual(declared());
  });

  it("every listed capability is checked", () => {
    expect(METHOD_LISTS.map(([n]) => n).sort()).toEqual(Object.keys(CAPABILITY_METHODS).sort());
  });

  it("sample (its part's own list; the call itself is the namespace)", () => {
    // `function json<T = unknown>(` is generic, so the scan reads `function name<` too.
    const declared = [...new Set([...contract("sample").matchAll(/^\s*function (\w+)[<(]/gm)].map(m => m[1]))].filter(n => n !== "sample").sort();
    expect([...SAMPLE_METHODS].sort()).toEqual(declared);
  });

  it("home (the caps part's own list, and on)", () => {
    expect([...HOME_METHODS, "on"].sort()).toEqual(members(contract("home"), "interface Home {"));
  });

  it("room (its part's own list)", () => {
    expect([...ROOM_METHODS].sort()).toEqual(functions(contract("room")));
  });

  it("each capability registers itself on ClaxCapabilityMap with the Capability members", () => {
    for (const name of [...Object.keys(CAPABILITY_METHODS), ...PART_CAPABILITIES]) {
      expect(contract(name), name).toMatch(new RegExp(`interface ClaxCapabilityMap \\{\\s*${name}: [^;]+ & Capability;\\s*\\}`));
    }
  });
});

const DB_BLOCKS = ["type DB = {", "type DocumentReference = {", "type Query = {", "type CollectionReference = Query & {", "type DbReadOnly = {", "type DbReadOnlyDocument = {", "type DbReadOnlyQuery = {", "type DbReadOnlyCollection = DbReadOnlyQuery & {"];
type Sigs = () => [string, string][];

/** Each capability's 1.0 signatures: its namespace's, and for `db` its references' and queries' too. */
const SIGNATURES: [string, Sigs][] = [
  ...["permissions", "artifact", "downloads", "user", "room", "sample"].map((n): [string, Sigs] => [n, () => functionSignatures(contract(n))]),
  ["comments", () => signatures(contract("comments"), "interface Comments {")],
  ["assets", () => signatures(contract("assets"), "interface Assets {")],
  ["db", () => DB_BLOCKS.flatMap(h => signatures(contract("db"), h))],
  ["notify", () => signatures(contract("notify"), "interface Notify {")],
  ["share", () => signatures(contract("share"), "interface Share {")],
  ["file", () => signatures(contract("file"), "interface FilePicker {")],
  ["camera", () => signatures(contract("camera"), "interface Camera {")],
  ["location", () => signatures(contract("location"), "interface Location {")],
  ["net", () => signatures(contract("net"), "interface Net {")],
  ["shell", () => signatures(contract("shell"), "interface Shell {")],
  ["home", () => signatures(contract("home"), "interface Home {")],
];

describe("SYNC_MEMBERS names the 1.0 members that return no promise", () => {
  it.each(SIGNATURES)("%s", (name, sigs) => {
    expect([...SYNC_MEMBERS[name as keyof typeof SYNC_MEMBERS][1]].sort()).toEqual(syncOf(sigs()));
  });

  it("every capability is checked, each at major 1 only", () => {
    expect(SIGNATURES.map(([n]) => n).sort()).toEqual(Object.keys(SYNC_MEMBERS).sort());
    expect(Object.keys(SYNC_MEMBERS).sort()).toEqual([...Object.keys(CAPABILITY_METHODS), ...PART_CAPABILITIES].sort());
    for (const [name, majors] of Object.entries(SYNC_MEMBERS)) expect(Object.keys(majors), name).toEqual(["1"]);
  });
});

describe("versions.json names exactly the served contract files", () => {
  it("the root at 1.1 and every capability at 1.0", () => {
    const names = [...Object.keys(CAPABILITY_METHODS), ...PART_CAPABILITIES].sort();
    expect(Object.keys(versions).sort()).toEqual(["clax", ...names].sort());
    for (const [name, list] of Object.entries(versions)) expect(list, name).toEqual([name === "clax" ? "1.1" : "1.0"]);
  });

  it("claude.ai's own names have no Clax contract", () => {
    for (const name of ["files", "mcp", "self"]) {
      expect(versions[name], name).toBeUndefined();
      expect(existsSync(resolve(CONTRACT_DIR, name)), name).toBe(false);
    }
  });

  it("one minor per major, each <major>.<minor>", () => {
    for (const [name, list] of Object.entries(versions)) {
      for (const v of list) expect(v, name).toMatch(/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/);
      const majors = list.map(v => v.split(".")[0]);
      expect(new Set(majors).size, name).toBe(majors.length);
    }
  });

  it("every listed version and each earlier minor of its major has its file, and every file is one of them", () => {
    const listed = Object.entries(versions).flatMap(([name, list]) => list.flatMap(v => {
      const [major, minor] = v.split(".").map(Number);
      return Array.from({ length: minor + 1 }, (_, m) => `${name}/${major}.${m}/${name}.d.ts`);
    })).sort();
    const onDisk: string[] = [];
    for (const dir of readdirSync(CONTRACT_DIR)) {
      const top = resolve(CONTRACT_DIR, dir);
      if (!statSync(top).isDirectory()) continue;
      for (const sub of readdirSync(top)) {
        const inner = resolve(top, sub);
        if (!statSync(inner).isDirectory()) continue;
        for (const file of readdirSync(inner)) if (file.endsWith(".d.ts")) onDisk.push(`${dir}/${sub}/${file}`);
      }
    }
    expect(onDisk.sort()).toEqual(listed);
  });
});

describe("the root contract", () => {
  const root = (v: string) => readFileSync(resolve(CONTRACT_DIR, `clax/${v}/clax.d.ts`), "utf8");

  it("1.1 is 1.0 with pack added: 1.0 has no pack", () => {
    expect(root("1.0")).not.toMatch(/\bpack\(/);
    expect(root("1.1")).toMatch(/^\s*pack\(name: string\): Promise<Pack \| null>;$/m);
    // Every member 1.0's Clax declares, 1.1's declares too.
    const clax = (v: string) => block(root(v).replace(/\/\*[\s\S]*?\*\//g, ""), "interface Clax extends");
    for (const line of clax("1.0").split("\n").map(l => l.trim()).filter(Boolean)) expect(clax("1.1"), line).toContain(line);
  });

  it("PackErrorCode names the codes a pack's call settles with, and calls exactly RETRYABLE's retryable", () => {
    const text = root("1.1");
    const codes = [...(/type PackErrorCode = ([^;]+);/.exec(text)?.[1] ?? "").matchAll(/"(\w+)"/g)].map(m => m[1]).sort();
    expect(codes).toEqual(["conflict", "forbidden", "invalid_args", "invalid_result", "provider_error", "unavailable", "unknown_outcome"]);
    const retryable = [...text.matchAll(/`(\w+)` \(`retryable: true`\)/g)].map(m => m[1]).sort();
    expect(retryable).toEqual([...RETRYABLE].sort());
  });
});
