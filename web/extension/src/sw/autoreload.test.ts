import { describe, expect, it } from "vitest";
import type { Thread } from "../../../shell/src/threads";
import type { PageView } from "../messages";
import {
  AUTO_RELOAD_KEY, AutoReload, MAX_ORIGINS, RELOAD_COOLDOWN_MS, RELOAD_DEBOUNCE_MS, RELOAD_SETTLE_MS, hasReloadChange,
} from "./autoreload";

const AID = "7q3k9mzx2b4t";
const ORIGIN = "http://localhost:5173";
const URL1 = `${ORIGIN}/`;
const T1 = "01J9AAAAAAAAAAAAAAAAAAAAAA";
const T2 = "01J9BBBBBBBBBBBBBBBBBBBBBB";

const page = (over: Partial<PageView> = {}): PageView => ({
  artifact_id: AID, origin: ORIGIN, path: "/", page_url: URL1, title: "Home", current_version: 1, url: `http://localhost:7480/a/${AID}`, ...over,
});

const thread = (id: string, over: Partial<Thread> = {}): Thread => ({
  id, artifact_id: AID, version_n: 1,
  anchor: { kind: "element", selector: "#save", quote: "Save", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" },
  status: "open", sent_to_agent: true, has_clip: false, clip_url: null, created_at: "2026-10-05T10:00:00Z",
  resolved_at: null, resolved_by: null, comments: [], feedback_state: null, addressed_pending: null, ...over,
});

function memory(initial: Record<string, unknown> = {}) {
  const data: Record<string, unknown> = structuredClone(initial);
  return {
    data,
    get: async (k: string) => (k in data ? { [k]: structuredClone(data[k]) } : {}),
    set: async (v: Record<string, unknown>) => { Object.assign(data, structuredClone(v)); },
  };
}

function harness(opts: { initial?: Record<string, unknown>; busy?: boolean; reloadResult?: () => Promise<void> } = {}) {
  let now = 0;
  let nextId = 1;
  let busy = opts.busy ?? false;
  const timers = new Map<number, { at: number; fn: () => void }>();
  const reloads: number[] = [];
  const states: { tabId: number; state: string }[] = [];
  const local = memory(opts.initial);
  let reloadImpl = opts.reloadResult ?? (async () => {});
  const ar = new AutoReload({
    local,
    isBusy: () => busy,
    reloadTab: tabId => { reloads.push(tabId); return reloadImpl(); },
    onStateChange: tabId => states.push({ tabId, state: ar.state(tabId) }),
    now: () => now,
    after: (ms, fn) => { const id = nextId++; timers.set(id, { at: now + ms, fn }); return id; },
    cancel: h => { timers.delete(h as number); },
  });
  const advance = (ms: number) => {
    const target = now + ms;
    while (true) {
      let earliest: [number, { at: number; fn: () => void }] | null = null;
      for (const entry of timers) {
        if (entry[1].at <= target && (!earliest || entry[1].at < earliest[1].at)) earliest = entry;
      }
      if (!earliest) break;
      timers.delete(earliest[0]);
      now = earliest[1].at;
      earliest[1].fn();
    }
    now = target;
  };
  return {
    ar, local, reloads, states, advance,
    setBusy: (b: boolean) => { busy = b; },
    setReload: (fn: () => Promise<void>) => { reloadImpl = fn; },
    pendingTimers: () => timers.size,
  };
}

describe("hasReloadChange", () => {
  it("triggers when an existing thread gains or updates addressed_pending.at", () => {
    const prev = [thread(T1)];
    const pending1 = [thread(T1, { addressed_pending: { harness: "claude", at: "2026-10-05T10:01:00Z" } })];
    const pending2 = [thread(T1, { addressed_pending: { harness: "claude", at: "2026-10-05T10:02:00Z" } })];
    expect(hasReloadChange(prev, pending1, page(), URL1)).toBe(true);
    expect(hasReloadChange(pending1, pending1, page(), URL1)).toBe(false);
    expect(hasReloadChange(pending1, pending2, page(), URL1)).toBe(true);
    // Clearing addressed_pending after a snapshot must never loop.
    expect(hasReloadChange(pending2, prev, page(), URL1)).toBe(false);
  });

  it("triggers when an existing open thread is resolved by an agent, and ignores viewer resolves and reopens", () => {
    const open = [thread(T1)];
    const byAgent = [thread(T1, { status: "resolved", resolved_by: "agent:claude" })];
    const byViewer = [thread(T1, { status: "resolved", resolved_by: "viewer:u_0123456789abcdef012345" })];
    const byUnknown = [thread(T1, { status: "resolved", resolved_by: null })];
    expect(hasReloadChange(open, byAgent, page(), URL1)).toBe(true);
    expect(hasReloadChange(byAgent, byAgent, page(), URL1)).toBe(false);
    expect(hasReloadChange(open, byViewer, page(), URL1)).toBe(false);
    expect(hasReloadChange(open, byUnknown, page(), URL1)).toBe(false);
    // Reopening a resolved thread does not trigger a reload.
    expect(hasReloadChange(byAgent, open, page(), URL1)).toBe(false);
  });

  it("ignores plain replies, newly added threads, empty prev, and missing pages", () => {
    const prev = [thread(T1)];
    const plainReply = [thread(T1, { comments: [{ id: "c1", thread_id: T1, author_kind: "agent", author_name: "claude", via_harness: "claude", body: "Clarifying?", created_at: "t" }] })];
    const added = [thread(T1), thread(T2, { addressed_pending: { harness: "claude", at: "t" } })];
    expect(hasReloadChange(prev, plainReply, page(), URL1)).toBe(false);
    expect(hasReloadChange(prev, added, page(), URL1)).toBe(false);
    expect(hasReloadChange([], added, page(), URL1)).toBe(false);
    expect(hasReloadChange(prev, [thread(T1, { addressed_pending: { harness: "claude", at: "t" } })], null, URL1)).toBe(false);
  });

  it("filters merged-page updates to threads matching the tab's current pathname", () => {
    const merged = page({ path: "/users/:id", merged: true, pattern: "/users/:id" });
    const prev = [thread(T1, { page_path: "/users/1" }), thread(T2, { page_path: "/users/2" })];
    const fixedOther = [prev[0], thread(T2, { page_path: "/users/2", addressed_pending: { harness: "claude", at: "t" } })];
    const fixedSame = [thread(T1, { page_path: "/users/1", addressed_pending: { harness: "claude", at: "t" } }), prev[1]];
    expect(hasReloadChange(prev, fixedOther, merged, `${ORIGIN}/users/1`)).toBe(false);
    expect(hasReloadChange(prev, fixedSame, merged, `${ORIGIN}/users/1`)).toBe(true);
    expect(hasReloadChange(prev, fixedSame, merged, "not-a-url")).toBe(false);
  });
});

describe("AutoReload", () => {
  it("debounces rapid consecutive triggers into a single reload and suppresses snapshots until the fresh overlay boots", () => {
    const h = harness();
    expect(h.ar.state(1)).toBe("idle");
    expect(h.ar.suppressSnapshot(1)).toBe(false);
    h.ar.trigger(1, ORIGIN);
    expect(h.ar.state(1)).toBe("scheduled");
    expect(h.ar.suppressSnapshot(1)).toBe(true);
    h.advance(200);
    h.ar.trigger(1, ORIGIN);
    h.advance(200);
    h.ar.trigger(1, ORIGIN);
    expect(h.reloads).toEqual([]);
    h.advance(RELOAD_DEBOUNCE_MS - 1);
    expect(h.reloads).toEqual([]);
    h.advance(1);
    expect(h.reloads).toEqual([1]);
    expect(h.ar.state(1)).toBe("reloading");
    expect(h.ar.isReloading(1)).toBe(true);
    expect(h.ar.suppressSnapshot(1)).toBe(true);
    // A stray route from the unloading document before documentReset is ignored.
    h.ar.overlayRoute(1);
    expect(h.ar.state(1)).toBe("reloading");
    // Once the document resets and the freshly injected overlay sends its route, reloading settles to idle.
    h.ar.documentReset(1);
    expect(h.ar.state(1)).toBe("reloading");
    h.ar.overlayRoute(1);
    expect(h.ar.state(1)).toBe("idle");
    expect(h.ar.suppressSnapshot(1)).toBe(false);
  });

  it("enforces the minimum cooldown between consecutive automatic reloads", () => {
    const h = harness();
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    h.ar.documentReset(1);
    h.ar.overlayRoute(1);
    expect(h.reloads).toEqual([1]);
    // A second trigger 200 ms later waits for the full cooldown (1500 ms from the previous completion).
    h.advance(200);
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_COOLDOWN_MS - 201);
    expect(h.reloads).toEqual([1]);
    h.advance(1);
    expect(h.reloads).toEqual([1, 1]);
  });

  it("defers while busy and resumes automatically once idle", () => {
    const h = harness({ busy: true });
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.ar.state(1)).toBe("deferred");
    expect(h.ar.suppressSnapshot(1)).toBe(true);
    expect(h.reloads).toEqual([]);
    // Repeat triggers while still busy stay deferred without flickering.
    const before = h.states.length;
    h.ar.trigger(1, ORIGIN);
    expect(h.ar.state(1)).toBe("deferred");
    expect(h.states.length).toBe(before);
    // Checking while still busy changes nothing.
    h.ar.checkBusy(1);
    expect(h.ar.state(1)).toBe("deferred");
    expect(h.reloads).toEqual([]);
    // Once idle, reload starts immediately.
    h.setBusy(false);
    h.ar.checkBusy(1);
    expect(h.ar.state(1)).toBe("reloading");
    expect(h.reloads).toEqual([1]);
    h.ar.documentReset(1);
    h.ar.overlayRoute(1);
    expect(h.ar.state(1)).toBe("idle");
  });

  it("overrides busy deferral and cooldown on reloadNow", () => {
    const h = harness({ busy: true });
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.ar.state(1)).toBe("deferred");
    h.ar.reloadNow(1);
    expect(h.ar.state(1)).toBe("reloading");
    expect(h.reloads).toEqual([1]);
    // Calling reloadNow again while already reloading is a no-op.
    h.ar.reloadNow(1);
    expect(h.reloads).toEqual([1]);
    h.ar.documentReset(1);
    h.ar.overlayRoute(1);
    // Reloading again immediately (within cooldown) still runs when explicitly requested.
    h.ar.reloadNow(1);
    expect(h.reloads).toEqual([1, 1]);
  });

  it("cancels scheduled or deferred reloads on a manual documentReset", () => {
    const h = harness();
    h.ar.trigger(1, ORIGIN);
    expect(h.ar.state(1)).toBe("scheduled");
    h.ar.documentReset(1);
    expect(h.ar.state(1)).toBe("idle");
    h.advance(RELOAD_DEBOUNCE_MS * 2);
    expect(h.reloads).toEqual([]);

    h.setBusy(true);
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.ar.state(1)).toBe("deferred");
    h.ar.documentReset(1);
    expect(h.ar.state(1)).toBe("idle");
  });

  it("queues one follow-up reload respecting cooldown if another change arrives while reloading", () => {
    const h = harness();
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.ar.state(1)).toBe("reloading");
    h.ar.trigger(1, ORIGIN);
    h.ar.documentReset(1);
    h.ar.overlayRoute(1);
    expect(h.ar.state(1)).toBe("scheduled");
    expect(h.reloads).toEqual([1]);
    h.advance(RELOAD_COOLDOWN_MS - 1);
    expect(h.reloads).toEqual([1]);
    h.advance(1);
    expect(h.reloads).toEqual([1, 1]);
  });

  it("recovers to idle on settle timeout or rejected reloadTab", async () => {
    const h = harness();
    h.ar.trigger(1, ORIGIN);
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.ar.state(1)).toBe("reloading");
    h.advance(RELOAD_SETTLE_MS - 1);
    expect(h.ar.state(1)).toBe("reloading");
    h.advance(1);
    expect(h.ar.state(1)).toBe("idle");
    expect(h.ar.suppressSnapshot(1)).toBe(false);

    h.setReload(() => Promise.reject(new Error("tab gone")));
    h.ar.reloadNow(1);
    expect(h.ar.state(1)).toBe("reloading");
    await Promise.resolve();
    await Promise.resolve();
    expect(h.ar.state(1)).toBe("idle");
  });

  it("persists per-origin preferences, cancels pending reloads when turned off, validates storage, and LRU-evicts past MAX_ORIGINS", async () => {
    const h = harness();
    expect(h.ar.isEnabled(ORIGIN)).toBe(true);
    h.ar.trigger(1, ORIGIN);
    expect(h.ar.state(1)).toBe("scheduled");
    h.ar.setEnabled(ORIGIN, false);
    expect(h.ar.isEnabled(ORIGIN)).toBe(false);
    expect(h.ar.state(1)).toBe("idle");
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.reloads).toEqual([]);
    // Future triggers on that origin are ignored.
    h.ar.trigger(1, ORIGIN);
    expect(h.ar.state(1)).toBe("idle");
    // Persisted across a fresh instance.
    const next = harness({ initial: h.local.data });
    await next.ar.load();
    expect(next.ar.isEnabled(ORIGIN)).toBe(false);
    expect(next.ar.isEnabled("http://localhost:5174")).toBe(true);

    // Invalid/corrupt storage values fall back to default true.
    const corrupt = harness({
      initial: { [AUTO_RELOAD_KEY]: { "javascript:x": false, [ORIGIN]: "no", "http://localhost:8000": false } },
    });
    await corrupt.ar.load();
    expect(corrupt.ar.isEnabled(ORIGIN)).toBe(true);
    expect(corrupt.ar.isEnabled("http://localhost:8000")).toBe(false);

    // LRU cap at MAX_ORIGINS.
    const capped = harness();
    for (let i = 0; i < MAX_ORIGINS + 5; i++) capped.ar.setEnabled(`http://localhost:${1000 + i}`, false);
    expect(Object.keys(capped.local.data[AUTO_RELOAD_KEY] as object)).toHaveLength(MAX_ORIGINS);
    expect(capped.ar.isEnabled("http://localhost:1000")).toBe(true);
    expect(capped.ar.isEnabled(`http://localhost:${1000 + MAX_ORIGINS + 4}`)).toBe(false);
  });

  it("clears timers and state on close", () => {
    const h = harness();
    h.ar.trigger(1, ORIGIN);
    expect(h.pendingTimers()).toBe(1);
    h.ar.close(1);
    expect(h.pendingTimers()).toBe(0);
    expect(h.ar.state(1)).toBe("idle");
    h.advance(RELOAD_DEBOUNCE_MS);
    expect(h.reloads).toEqual([]);
  });
});
