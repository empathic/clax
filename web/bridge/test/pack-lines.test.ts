// pack/lines.ts: the file and line of a pack an error's stack names, read
// from each browser's form of a stack and mapped through the descriptor's
// `modules`.
import { describe, expect, it } from "vitest";
import { lineOf, sourceLine } from "../src/pack/lines";

const SERVED = `https://7q3k9mzx2b4t.clax.dev/_clax/api/packs/board/lib.mjs?version=3&sha256=${"c".repeat(64)}`;
/** lib.js's 20 lines, then docs.js's 12 and rules/wip.js's 9, each module
 * after a line the site wrote. */
const MODULES = [
  { path: "lib.js", line: 1, lines: 20 },
  { path: "docs.js", line: 22, lines: 12 },
  { path: "rules/wip.js", line: 35, lines: 9 },
];

describe("the line of a pack an error was thrown at", () => {
  it("maps a served line to its module's file and line, and a line the site wrote to none", () => {
    expect(sourceLine(1, MODULES)).toEqual({ path: "lib.js", line: 1 });
    expect(sourceLine(20, MODULES)).toEqual({ path: "lib.js", line: 20 });
    expect(sourceLine(22, MODULES)).toEqual({ path: "docs.js", line: 1 });
    expect(sourceLine(43, MODULES)).toEqual({ path: "rules/wip.js", line: 9 });
    for (const generated of [0, 21, 34, 44]) expect(sourceLine(generated, MODULES), String(generated)).toBeNull();
    expect(sourceLine(1, [])).toBeNull();
  });

  it("reads a Chrome stack's first frame in the module", () => {
    const stack = [
      "TypeError: Cannot read properties of undefined (reading 'limit')",
      `    at checkWip (${SERVED}:38:22)`,
      `    at move (${SERVED}:9:5)`,
      "    at async runAt (https://7q3k9mzx2b4t.clax.dev/_clax/parts/pack.js:1:2000)",
    ].join("\n");
    expect(lineOf(stack, SERVED, MODULES)).toEqual({ path: "rules/wip.js", line: 4 });
  });

  it("reads a Firefox or Safari stack's first frame in the module", () => {
    const stack = [`move@${SERVED}:9:5`, "runAt@https://7q3k9mzx2b4t.clax.dev/_clax/parts/pack.js:1:2000", ""].join("\n");
    expect(lineOf(stack, SERVED, MODULES)).toEqual({ path: "lib.js", line: 9 });
  });

  it("is null for a generated line, another module's URL, or no stack", () => {
    expect(lineOf(`move@${SERVED}:21:1\nf@${SERVED}:9:5`, SERVED, MODULES)).toBeNull();
    expect(lineOf(`move@${SERVED.replace("version=3", "version=2")}:9:5`, SERVED, MODULES)).toBeNull();
    expect(lineOf(`move@${SERVED}:9:5`, SERVED, [])).toBeNull();
    expect(lineOf(undefined, SERVED, MODULES)).toBeNull();
    expect(lineOf("", SERVED, MODULES)).toBeNull();
  });
});
