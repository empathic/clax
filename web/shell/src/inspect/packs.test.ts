import { describe, expect, it } from "vitest";
import { shownText } from "../caps/shown-text";
import { BOARD_FILES } from "../test/packs";
import { type PackTests, accessWords, bindWords, dependsOnLines, fileOrder, limitWords, needsLines, packAgents, packSkills, refusedWords, testWords, useWords, wordsByOf, wordsByWords } from "./packs";

const t: PackTests = { build: "b", status: null, passed: null, total: null, binds: false, why: "tests_inconclusive" };

describe("a pack's words", () => {
  it("says whether the pack is current, or how many running runs still use it", () => {
    expect(useWords({ current: true, runs: 3 })).toBe("Current");
    expect(useWords({ current: false, runs: 1 })).toBe("Still used by 1 running run");
    expect(useWords({ current: false, runs: 2 })).toBe("Still used by 2 running runs");
  });

  it("says what this build knows of its tests, and why new runs leave it out", () => {
    expect(testWords(undefined)).toBeNull();
    expect(testWords({ ...t, status: "passed", passed: 2, total: 2, binds: true, why: null })).toBe("Its 2 library tests pass on this build of Clax.");
    expect(testWords({ ...t, status: "passed", passed: 0, total: 0 })).toBe("It has no library tests.");
    expect(testWords({ ...t, status: "failed", passed: 1, total: 3 })).toBe("Its tests fail on this build of Clax (1 of 3 pass).");
    expect(testWords(t)).toContain("have not run on this build");
    expect(testWords({ ...t, status: "inconclusive" })).toContain("are not run again on this build");
    expect(bindWords({ ...t, binds: true, why: null })).toBeNull();
    expect(bindWords({ ...t, why: "tests_failed" })).toBe("New ClaxBot runs leave it out: its tests failed here.");
    expect(bindWords(t)).toBe("New ClaxBot runs leave it out: its tests are not yet decided here.");
    expect(bindWords(undefined)).toBeNull();
  });

  it("never speaks of approving a pack", () => {
    const all = [
      testWords({ ...t, status: "failed" }), testWords(t), testWords({ ...t, status: "inconclusive" }),
      bindWords(t), bindWords({ ...t, why: "tests_failed" }),
      useWords({ current: false, runs: 1 }), ...dependsOnLines([{ name: "notes", hash: null, operations: ["list"] }]),
    ].join(" ");
    expect(all).not.toMatch(/approv|in force|waiting|serving|withdrawn|kept/i);
  });

  it("says needs as what the library reaches, and the packs it calls at their hashes", () => {
    expect(needsLines({ db: { read: ["cards"], write: ["cards/*"] }, packs: { notes: ["list"] } }))
      .toEqual(["Reads the collection cards", "Writes the collection cards/*", "Calls the pack “notes”: list"]);
    expect(needsLines({ db: { read: ["cards", "columns"], write: ["a", "b", "c"] } }))
      .toEqual(["Reads the collections cards and columns", "Writes the collections a, b and c"]);
    expect(needsLines({})).toEqual(["Reaches no documents and calls no other pack: it only computes."]);
    expect(needsLines(undefined)).toEqual([]);
    expect(dependsOnLines([{ name: "board", hash: `sha256:${"ab".repeat(32)}`, operations: ["move", "cards"] }])).toEqual(["Calls “board” (move, cards) at sha256:abababababab"]);
    expect(dependsOnLines(undefined)).toEqual([]);
    expect(accessWords({ name: "board.ask", access: "read", waits: true, answered_by: "page" })).toBe("reads, waits for the viewer, answered by the open page");
  });

  it("reads each agent's tier, operations, limits, words and start level from its files", () => {
    expect(packAgents(BOARD_FILES)).toEqual([{ name: "groomer", model: "quick", allow: ["board.cards", "board.move"], limits: {}, words: "You groom the board.", start: "owner" }]);
    expect(packAgents({ "agents/x.json": "{not json" })).toEqual([{ name: "x", model: null, allow: [], limits: {}, words: null, start: null }]);
    expect(packAgents({ "agents/y.json": '{"kind":"task","allow":[],"limits":{"max_steps":6,"max_run_credits":50},"words":"Inline.","start":"interact"}' }))
      .toEqual([{ name: "y", model: "default", allow: [], limits: { max_steps: 6, max_run_credits: 50 }, words: "Inline.", start: "interact" }]);
    // A words file the pack lacks shows no words; a file below agents/ is no agent.
    expect(packAgents({ "agents/z.json": '{"words":{"file":"gone.txt"}}', "agents/sub/w.json": "{}" })).toEqual([{ name: "z", model: "default", allow: [], limits: {}, words: null, start: "owner" }]);
    expect(packAgents(undefined)).toEqual([]);
    expect(limitWords({ max_steps: 6, max_run_credits: 50, max_run_minutes: 10 })).toBe("at most 6 steps, 50 credits and 10 minutes a run");
    expect(limitWords({ max_steps: 1 })).toBe("at most 1 step a run");
    expect(limitWords({})).toBe("no limits of its own: this Clax's apply");
    const env = { tiers: ["quick"], max_steps: 5, max_run_credits: 1000, max_run_minutes: 30 };
    expect(refusedWords({ name: "a", model: "complex", allow: [], limits: { max_steps: 6 }, words: null, start: "owner" }, env))
      .toEqual(["This Clax has no tier “complex”: a run of it is refused.", "6 steps is above this Clax's 5: a run of it is refused."]);
    expect(refusedWords({ name: "a", model: "complex", allow: [], limits: {}, words: null, start: "owner" }, undefined)).toEqual([]);
  });

  it("reads each skill's description, what it is about and its text from its files", () => {
    expect(packSkills(BOARD_FILES)).toEqual([{ name: "wip-limits", description: "How to move cards without breaking a column's limit.", about: ["board.move", "board.cards"], text: "Never move a card into a full column." }]);
    expect(packSkills({ "skills/s.json": '{"description":"D","text":"Inline."}' })).toEqual([{ name: "s", description: "D", about: [], text: "Inline." }]);
    expect(packSkills({ "skills/bad.json": "[1]" })).toEqual([{ name: "bad", description: null, about: [], text: null }]);
  });

  it("orders the files: agents, skills, surface, library, manifest, the rest", () => {
    expect(fileOrder(["pack.json", "lib.js", "surface.d.ts", "agents/a.txt", "skills/s.md", "z.txt"])).toEqual(["agents/a.txt", "skills/s.md", "surface.d.ts", "lib.js", "pack.json", "z.txt"]);
  });

  it("says who last wrote an agent's words, a ClaxBot run's as no person's", () => {
    const p = { agents: [
      { name: "groomer", words_by: { version: 3, kind: "claxbot" as const, run: "01JBOTRUN" } },
      { name: "picker", words_by: { version: 2, kind: "agent" as const } },
      { name: "sorter", words_by: { version: 1, kind: "person" as const } },
      { name: "lost", words_by: null },
    ] };
    expect(wordsByWords(wordsByOf(p, "groomer"))).toBe("Its words were last written by a ClaxBot run (01JBOTRUN) in v3, not published by a person.");
    expect(wordsByWords(wordsByOf(p, "picker"))).toBe("Its words were last written in v2, published by a person's agent.");
    expect(wordsByWords(wordsByOf(p, "sorter"))).toBe("Its words were last written in v1, published by a person.");
    expect(wordsByWords(wordsByOf(p, "lost"))).toBeNull();
    expect(wordsByWords(wordsByOf({}, "groomer"))).toBeNull();
  });

  it("shows each character that reorders or hides text by its code point", () => {
    expect(shownText("if (ok‮) {​}")).toBe("if (ok⟨U+202E⟩) {⟨U+200B⟩}");
    expect(shownText("plain <b>text</b>")).toBe("plain <b>text</b>");
  });
});
