import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api";
import { HASH1, HASH2, approval, packView } from "../test/packs";
import { carriesPacks } from "./pack-files";
import {
  accessWords, anywayWords, approvePack, defaultTicks, dependsOnLines, fileOrder, limitWords, needsLines, packAgents, packBarText, publishAnyway, servingApprovals, shownText, stateLabel, stateWords, testWords, undecidedOf, withdrawPack, withdrawWords,
} from "./pack-approval";

describe("the packs' words", () => {
  it("the bar names the version and each pack that waits", () => {
    expect(packBarText(5, [packView()])).toBe("v5 asks for: ClaxBot pack “board”");
    expect(packBarText(5, [packView(), packView({ name: "notes" })])).toBe("v5 asks for: ClaxBot packs “board”, “notes”");
  });

  it("each state says in plain words what it means for ClaxBot's runs", () => {
    expect(stateWords(packView())).toBe("Waits for your approval. ClaxBot does not use this pack until you approve it.");
    // A newer hash that waits leaves the older one in force, and says so.
    expect(stateWords(packView({ hash: HASH2, in_force: HASH1 }))).toBe(`Waits for your approval. Until then, ClaxBot's runs use the hash approved before (sha256:${"1".repeat(12)}).`);
    expect(stateWords(packView({ state: "in_force", in_force: HASH1 }))).toBe("In force: new ClaxBot runs on this clax use it.");
    expect(stateWords(packView({ state: "serving" }))).toContain("runs that started on it may still call it until they end");
    expect(stateWords(packView({ state: "withdrawn" }))).toBe("Withdrawn: ClaxBot's calls to it are refused, in runs already started too.");
    expect(stateLabel(packView({ state: "withdrawn" }))).toBe("Withdrawn: its calls are refused");
  });

  it("an earlier approved hash that is not withdrawn serves the runs that pinned it", () => {
    const p = packView({ hash: HASH2, state: "in_force", in_force: HASH2, approvals: [approval({ hash: HASH1 }), approval({ hash: HASH2, version: 4 })] });
    expect(servingApprovals(p).map(a => a.hash)).toEqual([HASH1]);
    expect(servingApprovals({ ...p, approvals: [approval({ hash: HASH1, withdrawn_at: "2026-11-21T00:00:00Z" })] })).toEqual([]);
  });

  it("withdrawing says what it does to runs in flight", () => {
    const w = withdrawWords("board");
    expect(w).toContain("No new ClaxBot run will use it");
    expect(w).toContain("runs already started on it are refused at their next call to it");
  });

  it("needs are said as what the library reaches", () => {
    expect(needsLines({ db: { read: ["cards"], write: ["cards/*"] }, packs: { notes: ["list"] } }))
      .toEqual(["Reads the collection cards", "Writes the collection cards/*", "Calls the pack “notes”: list"]);
    expect(needsLines({ db: { read: ["cards", "columns"], write: ["a", "b", "c"] } }))
      .toEqual(["Reads the collections cards and columns", "Writes the collections a, b and c"]);
    expect(needsLines({})).toEqual(["Reaches no documents and calls no other pack: it only computes."]);
    expect(dependsOnLines([{ name: "board", hash: `sha256:${"ab".repeat(32)}`, operations: ["move"] }]))
      .toEqual([`Calls “board” (move) at sha256:abababababab: approving pins that hash, and its calls run only while “board” is approved at it too.`]);
    expect(dependsOnLines(undefined)).toEqual([]);
    expect(accessWords({ name: "board.ask", access: "read", waits: true, answered_by: "page" })).toBe("reads, waits for the viewer, answered by the open page");
  });

  it("ticks first the route's default, of the operations the library answers", () => {
    expect(defaultTicks(packView({ thread_default: ["board.cards", "board.selection"] }))).toEqual(["board.cards"]);
  });

  it("reads each agent's model, operations and words from its files", () => {
    const [a] = packAgents(packView().texts);
    expect(a).toEqual({ name: "groomer", model: "quick", allow: ["board.cards", "board.move"], limits: {}, words: "You groom the board." });
    expect(packAgents({ "agents/x.json": "{not json" })).toEqual([{ name: "x", model: null, allow: [], limits: {}, words: null }]);
    // No model is the default tier; words may be inline; limits are read as given.
    expect(packAgents({ "agents/y.json": '{"kind":"task","allow":[],"limits":{"max_steps":6,"max_run_credits":50},"words":"Inline."}' }))
      .toEqual([{ name: "y", model: "default", allow: [], limits: { max_steps: 6, max_run_credits: 50 }, words: "Inline." }]);
    expect(limitWords({ max_steps: 6, max_run_credits: 50, max_run_minutes: 10 })).toBe("at most 6 steps, 50 credits and 10 minutes a run");
    expect(limitWords({ max_steps: 1 })).toBe("at most 1 step a run");
    expect(limitWords({})).toBe("no limits of its own: this Clax's apply");
    expect(fileOrder(["pack.json", "lib.js", "surface.d.ts", "agents/a.txt", "skills/s.md", "z.txt"])).toEqual(["agents/a.txt", "skills/s.md", "surface.d.ts", "lib.js", "pack.json", "z.txt"]);
  });

  it("shows each character that reorders or hides text by its code point", () => {
    expect(shownText("if (ok‮) {​}")).toBe("if (ok⟨U+202E⟩) {⟨U+200B⟩}");
    expect(shownText("plain <b>text</b>")).toBe("plain <b>text</b>");
  });

  it("asks the daemon only when the version carries packs/", () => {
    expect(carriesPacks({ "index.html": {}, "packs/board/pack.json": {} })).toBe(true);
    expect(carriesPacks({ "index.html": {}, "packsx.json": {} })).toBe(false);
    expect(carriesPacks(undefined)).toBe(false);
  });
});

describe("the packs' writes", () => {
  afterEach(() => vi.unstubAllGlobals());
  const calls: { url: string; init?: RequestInit }[] = [];
  function stub(answer: () => Response) {
    calls.length = 0;
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      return url === "/api/token" ? new Response(JSON.stringify({ token: "tk" })) : answer();
    }));
  }

  it("approvePack puts the version, the hash and the ticks shown, with the token", async () => {
    stub(() => new Response("{}"));
    await approvePack("a1", "board", 4, HASH1, ["board.cards", "board.move"]);
    const put = calls.find(c => c.url === "/api/artifacts/a1/pack-approvals/board")!;
    expect(put.init?.method).toBe("PUT");
    expect(new Headers(put.init?.headers).get("authorization")).toBe("Bearer tk");
    expect(JSON.parse(String(put.init?.body))).toEqual({ version: 4, hash: HASH1, thread_ops: ["board.cards", "board.move"] });
  });

  it("approvePack rejects a stale version with its status and code", async () => {
    stub(() => new Response(JSON.stringify({ error: { code: "stale_version", message: "newer", current: 5 } }), { status: 409 }));
    const e = await approvePack("a1", "board", 4, HASH1, []).catch(x => x);
    expect(e).toBeInstanceOf(ApiError);
    expect(e).toMatchObject({ status: 409, code: "stale_version" });
  });

  it("withdrawPack deletes the pack's approvals", async () => {
    stub(() => new Response(JSON.stringify({ withdrawn: [HASH1] })));
    await withdrawPack("a1", "board");
    expect(calls.find(c => c.url === "/api/artifacts/a1/pack-approvals/board")?.init?.method).toBe("DELETE");
  });
});

describe("the packs' tests", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("says what this build knows of a hash's tests", () => {
    const t = { build: "b", status: null, passed: null, total: null, accepted: null } as const;
    expect(testWords(packView())).toBeNull();
    expect(testWords(packView({ tests: { ...t, status: "passed", passed: 2, total: 2 } }))).toBe("Its 2 library tests pass on this build of Clax.");
    expect(testWords(packView({ tests: { ...t, status: "passed", passed: 0, total: 0 } }))).toBe("It has no library tests.");
    expect(testWords(packView({ tests: { ...t, status: "failed" } }))).toContain("fail on this build");
    expect(testWords(packView({ tests: t }))).toContain("have not run on this build");
    expect(testWords(packView({ tests: { ...t, status: "inconclusive", accepted: { by: "person:p_ana", accepted_at: "x", via: null } } })))
      .toBe("Its tests could not be decided on this machine; it was published anyway by person p_ana. It can be approved only once its tests pass; they run again in the background.");
  });

  it("reads the packs to publish anyway from a refusal, only on this daemon's accept route", () => {
    const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
    const e = (accept: unknown) => ({ code: "tests_inconclusive", packs: [{ pack: "board", hash: HASH1, accept }] });
    expect(undecidedOf(e({ method: "PUT", path }))).toEqual([{ pack: "board", hash: HASH1, path }]);
    expect(undecidedOf(e({ method: "PUT", path: "https://elsewhere.example/x" }))).toEqual([]);
    expect(undecidedOf(e({ method: "DELETE", path }))).toEqual([]);
    expect(undecidedOf({ ...e({ method: "PUT", path }), code: "tests_failed" })).toEqual([]);
    expect(undecidedOf(null)).toEqual([]);
    const words = anywayWords([{ pack: "board", hash: HASH1, path }]);
    expect(words).toContain("could not be decided on this machine");
    expect(words).toContain("The version is then published");
    expect(words).toContain("cannot be approved, and its library runs on nothing, until its tests pass");
  });

  it("publishAnyway puts each accept route with the token", async () => {
    const seen: { url: string; init?: RequestInit }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      seen.push({ url, init });
      return url === "/api/token" ? new Response(JSON.stringify({ token: "tk" })) : new Response("{}");
    }));
    const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
    await publishAnyway([{ pack: "board", hash: HASH1, path }]);
    const put = seen.find(c => c.url === path)!;
    expect(put.init?.method).toBe("PUT");
    expect(new Headers(put.init?.headers).get("authorization")).toBe("Bearer tk");
  });
});
