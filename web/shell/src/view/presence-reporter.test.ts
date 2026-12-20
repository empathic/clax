import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { visibility } from "../stream";
import type { ViewState } from "./artifact-controller";
import { PresenceReporter } from "./presence-reporter";

// The page's tickets (ticket.ts): none, as on a local daemon, unless a test holds one.
const tickets = vi.hoisted(() => ({ held: null as string | null }));
vi.mock("../ticket", async real => ({
  ...await real<typeof import("../ticket")>(),
  pageTickets: { get: async () => tickets.held, cached: () => tickets.held, known: () => tickets.held, forget() {} },
}));

const AID = "7q3k9mzx2b4t";
let bodies: Record<string, unknown>[] = [];
let urls: string[] = [];

function stub(focused: boolean) {
  bodies = [];
  urls = [];
  vi.stubGlobal("fetch", vi.fn(async (u: string, init?: RequestInit) => {
    urls.push(u);
    if (init?.body) bodies.push(JSON.parse(String(init.body)));
    return new Response(JSON.stringify({ people: [], viewing: 1 }));
  }));
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  return vi.spyOn(document, "hasFocus").mockReturnValue(focused);
}
const clock = () => (globalThis as unknown as { claxTestClock: { advance(ms: number): void } }).claxTestClock;
// Every reporter is disposed after its test, so one a failed test leaves cannot report into the next.
const made: PresenceReporter[] = [];
const reporter = () => {
  const r = new PresenceReporter(AID, () => ({ shareWhere: false }) as unknown as ViewState, () => true, () => {});
  made.push(r);
  return r;
};

afterEach(() => { tickets.held = null; for (const r of made.splice(0)) r.dispose(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

describe("PresenceReporter", () => {
  it("reports focus and idle time, never a timestamp", async () => {
    stub(true);
    const r = reporter();
    dispatchEvent(new Event("keydown"));
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    // The artifact's own route, which its clax's server answers where it holds the presence.
    expect(urls[0]).toBe(`/api/artifacts/${AID}/presence`);
    expect(bodies[0]).toMatchObject({ state: "here", focused: true });
    expect(typeof bodies[0].idle_ms).toBe("number");
    expect(Object.keys(bodies[0]).sort()).toEqual(["focused", "idle_ms", "state", "tab"]);
    // No ticket to be had: the report carries none.
    expect(new Headers(vi.mocked(fetch).mock.calls[0][1]?.headers).has("x-clax-ticket")).toBe(false);
    r.dispose();
  });

  it("backs its heartbeat off while reports fail, and beats every 30 s again once one goes through", async () => {
    stub(true);
    let down = true;
    let sent = 0;
    vi.stubGlobal("fetch", vi.fn(async () => {
      sent++;
      if (down) throw new TypeError("Failed to fetch");
      return new Response(JSON.stringify({ people: [], viewing: 1 }));
    }));
    const r = reporter();
    // A beat, and its answer heard: the report's request settles within a task.
    const beat = async () => { r.heartbeat(); await new Promise(res => setTimeout(res, 0)); };
    await beat();
    await vi.waitFor(() => expect(sent).toBe(1));
    // The next beat, 30 s on, is skipped: the first wait is 30 s ±20%.
    clock().advance(20_000);
    await beat();
    expect(sent).toBe(1);
    clock().advance(17_000);
    await beat();
    await vi.waitFor(() => expect(sent).toBe(2));
    // Failing again: the wait doubles.
    clock().advance(37_000);
    await beat();
    expect(sent).toBe(2);
    clock().advance(36_000);
    down = false;
    await beat();
    await vi.waitFor(() => expect(sent).toBe(3));
    // Through: the next beat goes out on time.
    clock().advance(30_000);
    await beat();
    await vi.waitFor(() => expect(sent).toBe(4));
  });

  it("leaves idle_ms out until the first input: a page opened in the background has none", async () => {
    stub(false);
    const r = reporter();
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    expect(bodies[0]).toMatchObject({ state: "here", focused: false });
    expect("idle_ms" in bodies[0]).toBe(false);
    dispatchEvent(new Event("keydown"));
    clock().advance(2000);
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].idle_ms).toBeGreaterThanOrEqual(2000);
    r.dispose();
  });

  it("counts a pointer move toward idle_ms only while the window has focus", async () => {
    const focus = stub(false);
    const r = reporter();
    // The pointer crosses a Clax window without focus, on its way elsewhere.
    dispatchEvent(new Event("pointermove"));
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    expect("idle_ms" in bodies[0]).toBe(false);
    expect(bodies[0].state).toBe("here");
    focus.mockReturnValue(true);
    clock().advance(2000);
    dispatchEvent(new Event("pointermove"));
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].idle_ms).toBeGreaterThanOrEqual(0);
    expect(bodies[1].idle_ms).toBeLessThan(1000);
    r.dispose();
  });

  it("watches a frame that already holds focus as it starts", async () => {
    const focus = stub(true);
    vi.spyOn(document, "activeElement", "get").mockReturnValue(document.createElement("iframe"));
    const r = reporter();
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    // The viewer leaves for another app with no blur in the shell window.
    focus.mockReturnValue(false);
    clock().advance(1000);
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].focused).toBe(false);
    r.dispose();
  });

  it("reports at once when the tab gains or loses focus", async () => {
    const focus = stub(true);
    const r = reporter();
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    focus.mockReturnValue(false);
    dispatchEvent(new Event("blur"));
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].focused).toBe(false);
    focus.mockReturnValue(true);
    dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(bodies.length).toBe(3));
    expect(bodies[2].focused).toBe(true);
    r.dispose();
  });

  it("reads focus again every second while it sits in the frame, and reports when it is lost", async () => {
    const focus = stub(true);
    const frame = document.createElement("iframe");
    const active = vi.spyOn(document, "activeElement", "get").mockReturnValue(frame);
    const r = reporter();
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    // Focus moves into the frame: the shell window hears a blur, but the document keeps focus.
    dispatchEvent(new Event("blur"));
    clock().advance(1000);
    expect(bodies.length).toBe(1);
    // The viewer leaves for another app: the shell window hears nothing.
    focus.mockReturnValue(false);
    clock().advance(1000);
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].focused).toBe(false);
    // Focus leaves the frame: the re-reads stop.
    active.mockReturnValue(document.body);
    focus.mockReturnValue(true);
    clock().advance(1000);
    await vi.waitFor(() => expect(bodies.length).toBe(3));
    expect(bodies[2].focused).toBe(true);
    focus.mockReturnValue(false);
    clock().advance(5000);
    expect(bodies.length).toBe(3);
    r.dispose();
  });

  it("reports the time since the last input as idle_ms", async () => {
    stub(true);
    const r = reporter();
    dispatchEvent(new Event("keydown"));
    clock().advance(5000);
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    expect(bodies[0].idle_ms).toBeGreaterThanOrEqual(5000);
    expect(bodies[0].idle_ms).toBeLessThan(6000);
    // A new input restarts the count (reports go out at most every 2 s).
    dispatchEvent(new Event("keydown"));
    clock().advance(2000);
    r.report(true);
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    expect(bodies[1].idle_ms).toBeGreaterThanOrEqual(2000);
    expect(bodies[1].idle_ms).toBeLessThan(3000);
    r.dispose();
  });

  it("carries the page's ticket, so a hosted Worker sends the report to the clax's shell object; leaving the page carries the one held", async () => {
    stub(true);
    tickets.held = "tk 1";
    const r = reporter();
    r.report(true);
    dispatchEvent(new Event("pagehide"));
    await vi.waitFor(() => expect(bodies.length).toBe(2));
    const sent = vi.mocked(fetch).mock.calls.map(([, i]) => new Headers(i?.headers).get("x-clax-ticket"));
    expect(sent).toEqual(["tk 1", "tk 1"]);
    r.dispose();
  });

  it("leaving the page reports away, unfocused, with idle_ms, on a keepalive request", async () => {
    stub(true);
    const r = reporter();
    dispatchEvent(new Event("keydown"));
    dispatchEvent(new Event("pagehide"));
    await vi.waitFor(() => expect(bodies.length).toBe(1));
    expect(urls[0]).toBe(`/api/artifacts/${AID}/presence`);
    expect(bodies[0]).toMatchObject({ state: "away", focused: false });
    expect(bodies[0].idle_ms).toBeGreaterThanOrEqual(0);
    expect(vi.mocked(fetch).mock.calls[0][1]?.keepalive).toBe(true);
    r.dispose();
  });
});

describe("PresenceReporter visibility", () => {
  // The reports go out through fetch (`putPresence` in presence-reporter.ts).
  const fetchSpy = vi.fn(async (_url: string, _init?: RequestInit) => new Response("{}", { status: 500 }));
  /** The state the last presence report sent. */
  const lastState = () => {
    const init = fetchSpy.mock.calls.at(-1)?.[1];
    return init ? (JSON.parse(String(init.body)) as { state: string }).state : undefined;
  };
  const state = { shareWhere: false, threads: [], selected: null } as unknown as ViewState;
  const rule = visibility.hidden;
  let r: PresenceReporter | null = null;
  beforeEach(() => {
    fetchSpy.mockClear();
    vi.stubGlobal("fetch", fetchSpy);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    visibility.hidden = rule;
    r?.dispose();
    r = null;
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "visible" });
  });

  it("follows the shared hidden rule, not the document's own visibility (app mode)", () => {
    // The app's WebView reports its document hidden while the app shows it.
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    visibility.hidden = () => false;
    r = new PresenceReporter("a1", () => state, () => true, () => {});
    r.report(true);
    expect(fetchSpy).toHaveBeenLastCalledWith("/api/artifacts/a1/presence", expect.objectContaining({ method: "PUT" }));
    expect(lastState()).toBe("here");
  });

  it("reports away when the rule says hidden, whatever the document says", () => {
    visibility.hidden = () => true;
    r = new PresenceReporter("a1", () => state, () => true, () => {});
    r.report(true);
    expect(lastState()).toBe("away");
  });
});
