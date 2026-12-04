import { describe, expect, it } from "vitest";
import { type CandidateBrief, type Check, whoProposed, namesOf, anyChecking, applyCandidateEvent, candidateFileUrl, onCandidateEvent, candidateLine, checkLine, checksText, costText, reasonText, shownCandidates } from "./candidates-model";

const brief = (over: Partial<CandidateBrief>): CandidateBrief => ({
  id: "c1", state: "checking", base: 2, version_n: null, reason: null, person: "u_ada", created_at: "2026-12-03T10:00:00.000Z",
  settled_at: null, url: "/api/artifacts/7q3k9mzx2b4t/candidates/c1", checks_done: 3, checks_total: 5, files_kept: true, ...over,
});

const check = (over: Partial<Check>): Check => ({
  id: "k1", name: "cases:board", pack: "board", hash: "sha256:x", build: "b", state: "passed", passed: 2, total: 3,
  failing: [], compute: 4096, credits_milli: 2000, charged: "*owner", started_at: "t", ended_at: "t", ...over,
});

describe("a candidate's line above the current version", () => {
  it("says who proposed it and how far its checks are while it checks", () => {
    expect(candidateLine(brief({}), "Ada")).toEqual({ title: "Proposed by Ada", sub: "checking, 3 of 5 checks", tone: "checking" });
    expect(checksText(1, 1)).toBe("1 of 1 check");
  });
  it("says why a refused one was not published, with its first failing case", () => {
    const c = brief({ state: "refused", reason: "tests_failed", failing_case: "move-to-doing", settled_at: "x" });
    expect(candidateLine(c, "Ada")).toEqual({ title: "Proposed by Ada", sub: "not published: a test failed (move-to-doing)", tone: "refused" });
    expect(candidateLine(brief({ state: "refused", reason: "conflict" }), "Bo").sub).toBe("not published: another version was published first");
    expect(reasonText("something_new")).toBe("something new");
  });
});

describe("who proposed it", () => {
  it("is you, the owner, Clax, the person's name, or their ID", () => {
    const names = new Map([["u_bo", "Bo"]]);
    expect(whoProposed("u_ada", { me: "u_ada", owner: false })).toBe("you");
    expect(whoProposed("*owner", { me: "u_ada", owner: false })).toBe("the owner");
    // The owner is recorded as *owner, whatever their public ID.
    expect(whoProposed("*owner", { me: "u_own", owner: true })).toBe("you");
    expect(whoProposed("*owner", { me: null, owner: true })).toBe("you");
    expect(whoProposed("u_bo", { me: "u_ada", owner: false, names })).toBe("Bo");
    expect(whoProposed("u_cy", { me: "u_ada", owner: false, names })).toBe("u_cy");
    expect(whoProposed(null, { me: "u_ada", owner: false })).toBe("Clax");
  });

  it("knows the names of the people who commented", () => {
    const comment = (id: string, kind: "viewer" | "agent", pid: string | null, name: string) =>
      ({ id, thread_id: "t", author_kind: kind, author_name: name, author_public_id: pid, via_harness: null, body: "", created_at: "" });
    const threads = [{ comments: [comment("1", "viewer", "u_bo", "Bo"), comment("2", "agent", "u_bo", "Bo's agent"), comment("3", "viewer", null, "Guest")] }];
    expect([...namesOf(threads as never)]).toEqual([["u_bo", "Bo"]]);
  });
});

describe("which candidates show", () => {
  it("shows those checking, then the refused ones still kept, newest first, and no published one", () => {
    const list = [
      brief({ id: "old", created_at: "2026-12-01T00:00:00Z" }),
      brief({ id: "new", created_at: "2026-12-02T00:00:00Z" }),
      brief({ id: "gone", state: "refused", reason: "tests_failed", files_kept: false }),
      brief({ id: "kept", state: "refused", reason: "tests_failed" }),
      brief({ id: "made", state: "published", version_n: 3 }),
    ];
    expect(shownCandidates(list).map(c => c.id)).toEqual(["new", "old", "kept"]);
    expect(anyChecking(list)).toBe(true);
    expect(anyChecking([brief({ state: "refused", reason: "x" })])).toBe(false);
  });
  it("follows an event for a candidate it holds and asks for a refetch of one it does not", () => {
    const list = [brief({})];
    const next = applyCandidateEvent(list, { candidate_id: "c1", state: "published", checks_done: 5, checks_total: 5 });
    expect(next?.[0]).toMatchObject({ state: "published", checks_done: 5 });
    expect(list[0].state).toBe("checking");
    expect(applyCandidateEvent(list, { candidate_id: "other", state: "checking", checks_done: 0, checks_total: 1 })).toBeNull();
  });
  it("reads the list again for a candidate that settled, one it does not hold, or a read in flight", () => {
    const list = [brief({})];
    const ev = (candidate_id: string, state: CandidateBrief["state"]) => ({ candidate_id, state, checks_done: 1, checks_total: 5 });
    expect(onCandidateEvent(list, ev("c1", "checking"), false)).toEqual({ next: [brief({ checks_done: 1, checks_total: 5 })], reread: false });
    expect(onCandidateEvent(list, ev("c1", "checking"), true).reread).toBe(true);
    expect(onCandidateEvent(list, ev("c1", "refused"), false)).toMatchObject({ next: [{ state: "refused" }], reread: true });
    expect(onCandidateEvent(list, ev("other", "checking"), false)).toEqual({ next: null, reread: true });
  });
});

describe("a check", () => {
  it("reads as its name and its counts, or its state", () => {
    expect(checkLine(check({}))).toBe("cases:board · 2 of 3 cases passed");
    expect(checkLine(check({ state: "running", passed: null, total: null }))).toBe("cases:board · running");
    expect(checkLine(check({ state: "skipped", passed: null, total: null }))).toBe("cases:board · skipped");
  });
  it("says what it cost and whom it charged", () => {
    expect(costText(check({}))).toBe("2 credits charged to the owner");
    expect(costText(check({ credits_milli: 1500, charged: "u_ada" }))).toBe("1.500 credits charged to u_ada");
    expect(costText(check({ credits_milli: 0, compute: 0 }))).toBeNull();
  });
  it("names a candidate's file by its route", () => {
    expect(candidateFileUrl(brief({}), "packs/board/lib js.js")).toBe("/api/artifacts/7q3k9mzx2b4t/candidates/c1/files/packs/board/lib%20js.js");
  });
});
