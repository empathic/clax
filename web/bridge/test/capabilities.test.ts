import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { CAPABILITY_METHODS, PART_CAPABILITIES } from "../src/capabilities";
import { HOME_METHODS } from "../src/caps/home";
import { ROOM_METHODS } from "../src/caps/room";
import { SAMPLE_METHODS } from "../src/caps/sample";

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
    expect([...CAPABILITY_METHODS[name]].sort()).toEqual(declared());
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

describe("versions.json names exactly the served contract files", () => {
  it("the root and every capability, each at 1.0", () => {
    const names = [...Object.keys(CAPABILITY_METHODS), ...PART_CAPABILITIES].sort();
    expect(Object.keys(versions).sort()).toEqual(["clax", ...names].sort());
    for (const [name, list] of Object.entries(versions)) expect(list, name).toContain("1.0");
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

  it("every listed version has its file, and every file is listed", () => {
    const listed = Object.entries(versions).flatMap(([name, list]) => list.map(v => `${name}/${v}/${name}.d.ts`)).sort();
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
