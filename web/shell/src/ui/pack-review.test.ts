import { afterEach, describe, expect, it, vi } from "vitest";
import type { PackApprovalsView } from "../caps/pack-approval";
import { HASH1, HASH2, packView, packsAnswer } from "../test/packs";
import { PackReview, STALE } from "./pack-review.svelte";

vi.mock("../api", async orig => ({ ...(await orig<typeof import("../api")>()), getToken: () => Promise.resolve("tok") }));

type Call = { method: string; url: string; body?: unknown };
/** A daemon whose GET answers `reads` in turn (the last one again after), and whose PUT and DELETE answer `write`. */
function daemon(reads: PackApprovalsView[], write: () => Response = () => new Response("{}")) {
  const calls: Call[] = [];
  let n = 0;
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
    const method = init.method ?? "GET";
    calls.push({ method, url, body: typeof init.body === "string" ? JSON.parse(init.body) : undefined });
    if (method === "GET") return new Response(JSON.stringify(reads[Math.min(n++, reads.length - 1)]));
    return write();
  }));
  return calls;
}
const stale = () => new Response(JSON.stringify({ error: { code: "stale_version", message: "the pack changed", current: 5 } }), { status: 409 });
afterEach(() => vi.unstubAllGlobals());

describe("PackReview", () => {
  it("approves the version and hash shown, closes and reads the packs again", async () => {
    const calls = daemon([packsAnswer(), packsAnswer([packView({ state: "in_force", in_force: HASH1 })])]);
    const r = new PackReview("a1");
    await r.load();
    expect(r.barPacks.map(p => p.name)).toEqual(["board"]);
    r.review("board");
    await r.approve(["board.cards"]);
    expect(calls.filter(c => c.method === "PUT")).toEqual([{ method: "PUT", url: "/api/artifacts/a1/pack-approvals/board", body: { version: 4, hash: HASH1, thread_ops: ["board.cards"] } }]);
    expect(r.reviewing).toBeNull();
    expect(r.barPacks).toEqual([]);
  });

  it("a stale version reloads, keeps the dialog on the pack as it now is, says it changed, and does not approve again", async () => {
    const now = packsAnswer([packView({ hash: HASH2, in_force: null })], 5);
    const calls = daemon([packsAnswer(), now], stale);
    const r = new PackReview("a1");
    await r.load();
    r.review("board");
    await r.approve(["board.cards", "board.move"]);
    expect(calls.filter(c => c.method === "PUT")).toHaveLength(1);
    expect(calls.filter(c => c.method === "GET")).toHaveLength(2);
    expect(r.reviewing).toBe("board");
    expect(r.pack?.hash).toBe(HASH2);
    expect(r.view?.version).toBe(5);
    expect(r.notice).toBe(STALE);
    expect(r.busy).toBe(false);
  });

  it("a stale version whose pack is gone closes the dialog and says nothing was approved", async () => {
    daemon([packsAnswer(), packsAnswer([], 5)], stale);
    const r = new PackReview("a1");
    await r.load();
    r.review("board");
    await r.approve([]);
    expect(r.reviewing).toBeNull();
    expect(r.gone).toBe("The current version no longer carries the pack “board”. Nothing was approved.");
  });

  it("another refusal is said in the dialog, which stays on the same pack", async () => {
    daemon([packsAnswer()], () => new Response(JSON.stringify({ error: { code: "admin_only", message: "only the owner approves" } }), { status: 403 }));
    const r = new PackReview("a1");
    await r.load();
    r.review("board");
    await r.approve([]);
    expect(r.notice).toBe("Could not approve the pack: only the owner approves");
    expect(r.pack?.hash).toBe(HASH1);
  });

  it("Not now hides the bar for that hash only", async () => {
    daemon([packsAnswer(), packsAnswer([packView({ hash: HASH2 })])]);
    const r = new PackReview("a1");
    await r.load();
    r.notNow(r.view!.packs[0]);
    expect(r.barPacks).toEqual([]);
    await r.load();
    expect(r.barPacks.map(p => p.hash)).toEqual([HASH2]);
  });

  it("withdraw deletes every hash of the pack and reads the packs again", async () => {
    const calls = daemon([packsAnswer([packView({ state: "in_force", in_force: HASH1 })]), packsAnswer([packView({ state: "withdrawn" })])], () => new Response(JSON.stringify({ withdrawn: [HASH1] })));
    const r = new PackReview("a1");
    await r.load();
    await r.withdraw("board");
    expect(calls.filter(c => c.method === "DELETE").map(c => c.url)).toEqual(["/api/artifacts/a1/pack-approvals/board"]);
    expect(r.view?.packs[0].state).toBe("withdrawn");
  });
});

describe("publishing anyway", () => {
  const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
  const refused = { code: "tests_inconclusive", message: "m", packs: [{ pack: "board", hash: HASH1, accept: { method: "PUT", path } }] };

  it("offers the packs a tests_inconclusive refusal names, and nothing for any other", () => {
    const r = new PackReview("a1");
    r.offer({ code: "tests_failed", packs: refused.packs });
    expect(r.undecided).toBeNull();
    r.offer({ ...refused, packs: [{ pack: "board", hash: HASH1 }] });
    expect(r.undecided).toBeNull();
    r.offer(refused);
    expect(r.undecided).toEqual([{ pack: "board", hash: HASH1, path }]);
    r.decline();
    expect(r.undecided).toBeNull();
  });

  it("accepts each pack on confirmation, then publishes again and reads the packs", async () => {
    const calls = daemon([packsAnswer()]);
    const r = new PackReview("a1");
    const retry = vi.fn(async () => {});
    r.offer(refused, retry);
    expect(await r.publishAnyway()).toBe(true);
    expect(calls.filter(c => c.method === "PUT").map(c => c.url)).toEqual([path]);
    expect(retry).toHaveBeenCalledTimes(1);
    expect(r.undecided).toBeNull();
  });

  it("keeps the offer open with the refusal when it is not accepted, and publishes nothing", async () => {
    daemon([packsAnswer()], () => new Response(JSON.stringify({ error: { code: "not_inconclusive", message: "decided" } }), { status: 409 }));
    const r = new PackReview("a1");
    const retry = vi.fn(async () => {});
    r.offer(refused, retry);
    expect(await r.publishAnyway()).toBe(false);
    expect(retry).not.toHaveBeenCalled();
    expect(r.undecided).not.toBeNull();
    expect(r.anywayNotice).toContain("decided");
  });
});
