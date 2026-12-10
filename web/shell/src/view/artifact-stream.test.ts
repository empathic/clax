import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { StreamEvent } from "../stream";
import type { Thread } from "../threads";
import { settled } from "../test/settled";
import { ThreadSync } from "./thread-sync";

let on: ((e: StreamEvent) => void) | null = null;
/** The callers the module asked the page's stream to reopen as. */
const reopens: (string | undefined)[] = [];
/** The topics the module asked the page's stream to ask for again. */
const retried: string[][] = [];
vi.mock("../stream", () => ({
  pageStream: () => ({ watch: (_t: string[], f: (e: StreamEvent) => void) => { on = f; return () => { on = null; }; }, reconnect: (c?: string) => { reopens.push(c); }, retry: (t: string[]) => { retried.push([...t]); } }),
}));
const { ArtifactStream, keepState, onArtifactEvent, stateOf } = await import("./artifact-stream");
const { getToken } = await import("../api");

const A = "7q3k9mzx2b4t";
const comment = (id: string) => ({ id, thread_id: "t1", author_kind: "viewer", author_name: "V", via_harness: null, body: id, created_at: "x" });
const delta = (status: "open" | "resolved", count: number, last: string) =>
  ({ type: "thread", topic: `artifact:${A}`, artifact_id: A, thread: { id: "t1", status, comment_count: count, last_comment: comment(last) } }) as unknown as StreamEvent;

let answers: ((t: unknown) => void)[] = [];
beforeEach(() => {
  answers = [];
  // The token and viewer lookups answer at once; each thread fetch waits for the test.
  vi.stubGlobal("fetch", vi.fn((url: string) => url === "/api/token" ? Promise.resolve(new Response(JSON.stringify({ token: "tk" })))
    : url === "/api/viewers/me" ? Promise.resolve(new Response(JSON.stringify({ viewer: { public_id: "u_1", display_name: null, created_at: "x" } })))
    : new Promise(resolve => {
      answers.push(thread => resolve(new Response(JSON.stringify({ thread }), { status: 200 })));
    })));
});
afterEach(() => vi.unstubAllGlobals());

describe("the artifact stream", () => {
  it("asks for the owner's stream when a token request succeeds after a failed one", async () => {
    reopens.length = 0;
    let fail = true;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url !== "/api/token") throw new Error(`unexpected ${url}`);
      return fail ? new Response("{}", { status: 500 }) : new Response(JSON.stringify({ token: "tk" }));
    }));
    expect(await getToken()).toBeNull();
    expect(reopens).toEqual([]);
    fail = false;
    expect(await getToken()).toBe("tk");
    expect(reopens).toEqual(["admin"]);
  });


  it("a thread fetched whole never undoes a delta that arrived while it was in flight", async () => {
    let threads: Thread[] = [];
    const sync = new ThreadSync(f => { threads = f(threads); });
    const s = new ArtifactStream(A, {
      threads: () => threads,
      presence: () => [],
      changeThreads: f => sync.change(f),
      beginThread: tid => sync.beginThread(tid),
      event: () => {},
      page: () => {},
      spectate: () => {},
      seated: () => {},
      disposed: () => false,
    });
    // Two comments counted, one known: the thread is fetched whole.
    on!(delta("open", 2, "c2"));
    expect(answers).toHaveLength(1);
    // Meanwhile it is resolved: still a comment short, so fetched again.
    on!(delta("resolved", 2, "c2"));
    expect(answers).toHaveLength(2);
    // The second fetch answers first; the first, from before the resolve, last.
    answers[1]({ id: "t1", status: "resolved", comments: [comment("c1"), comment("c2")] });
    await vi.waitFor(() => expect(threads[0].comments).toHaveLength(2));
    answers[0]({ id: "t1", status: "open", comments: [comment("c1"), comment("c2")] });
    // Once the late answer's body is read and handled.
    await settled();
    expect(threads).toHaveLength(1);
    expect(threads[0].status).toBe("resolved");
    s.stop();
  });
  it("keeps a delivery state heard before its thread, and gives it to the thread when it arrives", () => {
    let threads: Thread[] = [];
    const sync = new ThreadSync(f => { threads = f(threads); });
    const s = new ArtifactStream(A, {
      threads: () => threads, presence: () => [], changeThreads: f => sync.change(f), beginThread: tid => sync.beginThread(tid),
      event: () => {}, page: () => {}, spectate: () => {}, seated: () => {}, disposed: () => false,
    });
    const state = { thread_id: "t1", state: "withheld", tier: null, since: "x", resends: 0, exhausted: false, approver: "Sam", mine: true };
    on!({ type: "feedback_state", topic: `artifact:${A}`, artifact_id: A, ...state } as unknown as StreamEvent);
    expect(threads).toEqual([]);
    on!(delta("open", 1, "c1"));
    expect(threads[0].feedback_state).toEqual(state);
    // Held once only: the next thread event keeps the thread's own state.
    on!(delta("open", 1, "c1"));
    expect(threads[0].feedback_state).toEqual(state);
    s.stop();
  });

  it.each([["with", true], ["without", false]])("never applies a state kept early over a newer one once the first load brought its thread (%s a newer state heard)", (_, newer) => {
    let threads: Thread[] = [];
    const sync = new ThreadSync(f => { threads = f(threads); });
    const s = new ArtifactStream(A, {
      threads: () => threads, presence: () => [], changeThreads: f => sync.change(f), beginThread: tid => sync.beginThread(tid),
      // The view applies a state for a thread it holds, as onArtifactEvent does.
      event: e => { if (e.type === "feedback_state") sync.change(ts => ts.map(t => t.id === e.thread_id ? { ...t, feedback_state: stateOf(e) } : t)); },
      page: () => {}, spectate: () => {}, seated: () => {}, disposed: () => false,
    });
    const state = (since: string) => ({ thread_id: "t1", state: "sent", tier: null, since, resends: 0, exhausted: false });
    const heard = (since: string) => on!({ type: "feedback_state", topic: `artifact:${A}`, artifact_id: A, ...state(since) } as unknown as StreamEvent);
    on!({ type: "ready", topic: `artifact:${A}` } as unknown as StreamEvent);
    // A state for t1 before the first load answered: no view holds t1 yet.
    heard("1");
    // The load brings t1 with a newer state; a newer one still may be heard.
    sync.change(() => [{ id: "t1", status: "open", comments: [comment("c1")], feedback_state: state("2") } as unknown as Thread]);
    if (newer) heard("3");
    const newest = newer ? "3" : "2";
    expect(threads[0].feedback_state?.since).toBe(newest);
    // A reply's thread event keeps the newest state, never the one kept early.
    on!(delta("open", 2, "c2"));
    expect(threads[0].feedback_state?.since).toBe(newest);
    s.stop();
  });

  it("refetches when the daemon refuses the artifact's topic (it was deleted before the view subscribed)", () => {
    const heard: unknown[] = [];
    const s = new ArtifactStream(A, {
      threads: () => [], presence: () => [], changeThreads: () => {}, beginThread: () => () => {},
      event: e => heard.push(e), page: () => {}, spectate: () => {}, seated: () => {}, disposed: () => false,
    });
    on!({ type: "refused", topic: `presence:${A}`, code: "not_found" });
    expect(heard).toEqual([]);
    on!({ type: "refused", topic: `artifact:${A}`, code: "not_found" });
    expect(heard).toEqual([{ type: "resync", topic: `artifact:${A}` }]);
    s.stop();
  });
  it("turns spectator when the daemon has no live seat, and asks again on Join live", () => {
    const heard: string[] = [];
    const s = new ArtifactStream(A, {
      threads: () => [], presence: () => [], changeThreads: () => {}, beginThread: () => () => {},
      event: e => heard.push(`event:${e.type}`), page: () => {}, spectate: c => heard.push(`spectate:${c}`), seated: () => heard.push("seated"), disposed: () => false,
    });
    on!({ type: "refused", topic: `artifact:${A}`, code: "no_live_seat" });
    on!({ type: "refused", topic: `working:${A}`, code: "seat_idle" });
    // A seat code on another artifact's topic is not this view's.
    on!({ type: "refused", topic: `artifact:other`, code: "no_live_seat" });
    expect(heard).toEqual(["spectate:no_live_seat", "spectate:seat_idle"]);
    retried.length = 0;
    s.rejoin();
    expect(retried).toEqual([[`artifact:${A}`, `presence:${A}`, `working:${A}`]]);
    on!({ type: "ready" });
    expect(heard.slice(2)).toEqual(["seated", "event:ready"]);
    s.stop();
  });
});

describe("delivery states", () => {
  const s = (o: Record<string, unknown>) => ({ thread_id: "t", state: "withheld" as const, tier: null, since: "x", resends: 0, exhausted: false, ...o });
  const thread = (o: Record<string, unknown>) => ({ id: "t", comments: [], ...o }) as unknown as Thread;
  it("keeps the state this viewer read when a thread event carries none", () => {
    const held = s({ approver: "Sam", mine: true });
    expect(keepState(thread({ feedback_state: held }), thread({ status: "open" })).feedback_state).toEqual(held);
    expect(keepState(undefined, thread({})).feedback_state).toBeNull();
    expect(keepState(thread({ feedback_state: held }), thread({ feedback_state: null })).feedback_state).toBeNull();
  });
  it("takes a feedback_state event's state whole, whose approval and mine included", () => {
    expect(stateOf({ ...s({ state: "declined", approver: "Sam", mine: true }), artifact_id: "a", topic: "artifact:a" } as never)).toEqual(s({ state: "declined", approver: "Sam", mine: true }));
    expect(stateOf(s({ state: "sent", tier: "piggyback" }))).toEqual(s({ state: "sent", tier: "piggyback" }));
    // No delivery left (a resolve withdrew every row): no state.
    expect(stateOf(s({ state: null }) as never)).toBeNull();
  });
});

describe("the version menu's candidates", () => {
  type Brief = import("./candidates-model").CandidateBrief;
  const brief = (o: Partial<Brief> = {}): Brief => ({
    id: "c1", state: "checking", base: 3, version_n: null, reason: null, person: "*owner", created_at: "2026-12-03T10:00:00Z",
    settled_at: null, url: `/api/artifacts/${A}/candidates/c1`, checks_done: 0, checks_total: 2, files_kept: true, ...o,
  });
  /** A view as onArtifactEvent reads it, holding `versions` (none loaded yet when undefined). */
  function view(versions?: { n: number; files: Record<string, unknown> }[], candidates: Brief[] = []) {
    let s = { candidates, data: versions ? { versions } : null } as unknown as { candidates: Brief[] };
    return {
      id: A, disposed: false, host: null, latestKnown: 99, ownPublish: { active: 0 }, pinnedVersion: null, clock: 0, reporter: null,
      shown: () => 3, refreshAgents: () => {}, loadThreads: () => {}, loadDrafts: () => {}, tagTicket: () => 0, approvalTicket: () => 0,
      state: { get: () => s },
      set: (p: object | ((x: typeof s) => object)) => { s = { ...s, ...(typeof p === "function" ? p(s) : p) }; },
      get candidates() { return s.candidates; },
    };
  }
  const withChecks = [{ n: 3, files: { "index.html": {}, "verdict.txt": {} } }];
  /** Each candidates read, held until the test answers it. */
  let reads: ((list: Brief[]) => void)[] = [];
  beforeEach(() => {
    reads = [];
    vi.stubGlobal("fetch", vi.fn((url: string) => url === `/api/artifacts/${A}/candidates?kept=true`
      ? new Promise(resolve => reads.push(candidates => resolve(new Response(JSON.stringify({ candidates }), { status: 200 }))))
      : Promise.reject(new Error(`unexpected ${url}`))));
  });
  const candidate = (state: Brief["state"], done: number) => ({ type: "candidate" as const, artifact_id: A, candidate_id: "c1", state, checks_done: done, checks_total: 2 });

  it("reads a candidate that settled, so a refused one shows its reason and the check that refused it", async () => {
    const v = view(withChecks, [brief()]);
    onArtifactEvent(v as never, candidate("refused", 2));
    await settled();
    expect(reads).toHaveLength(1);
    reads[0]([brief({ state: "refused", checks_done: 2, reason: "check_failed", refused_by: "fake:verdict" })]);
    await settled();
    expect(v.candidates).toEqual([brief({ state: "refused", checks_done: 2, reason: "check_failed", refused_by: "fake:verdict" })]);
  });

  it("never lets a read from before a candidate event put the candidate back as it was", async () => {
    const v = view(withChecks, [brief()]);
    // A version event starts a read; the candidate settles while it is in flight.
    onArtifactEvent(v as never, { type: "version", artifact_id: A, n: 4 });
    await settled();
    expect(reads).toHaveLength(1);
    onArtifactEvent(v as never, candidate("refused", 2));
    await settled();
    expect(v.candidates[0].state).toBe("refused");
    // The read the settling started answers first, the older one last.
    const refused = brief({ state: "refused", checks_done: 2, reason: "check_failed" });
    reads[1]([refused]);
    await settled();
    reads[0]([brief()]);
    await settled();
    expect(v.candidates).toEqual([refused]);
  });

  it("follows a check's progress from the event alone", async () => {
    const v = view(withChecks, [brief()]);
    onArtifactEvent(v as never, candidate("checking", 1));
    await settled();
    expect(reads).toHaveLength(0);
    expect(v.candidates).toEqual([brief({ checks_done: 1 })]);
  });
});

describe("the Comments switch", () => {
  it("a comments event turns the view's commenting off and on", () => {
    const heard: boolean[] = [];
    const view = { disposed: false, host: null, noteComments: (open: boolean) => heard.push(open) };
    onArtifactEvent(view as never, { type: "comments", artifact_id: A, comments: false });
    onArtifactEvent(view as never, { type: "comments", artifact_id: A, comments: true });
    expect(heard).toEqual([false, true]);
  });
});
