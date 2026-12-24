import { afterEach, describe, expect, it, vi } from "vitest";
import { PART_TIMEOUT_MS } from "../../../bridge/src/part-loader";
import { COMMENT_UNLOADED } from "../failure";
import { ID, artifact, artifactViewHooks, fromFrame, mountView, page, waitFor } from "../test/artifact-view";
import { MOUNT_TIMEOUT_MS } from "../test/timeouts";

// Comment mode turned on before the page has greeted the shell: nothing can
// reach the page yet, so the wait has a limit of its own.
describe("comment mode turned on before the page has greeted", { timeout: MOUNT_TIMEOUT_MS }, () => {
  artifactViewHooks();
  let visibility = "visible";
  const turn = (v: "hidden" | "visible") => { visibility = v; document.dispatchEvent(new Event("visibilitychange")); };
  afterEach(() => {
    vi.restoreAllMocks();
    Reflect.deleteProperty(document, "visibilityState");
  });

  const mount = async () => {
    visibility = "visible";
    Object.defineProperty(document, "visibilityState", { get: () => visibility, configurable: true });
    const view = await mountView(async url => new Response(JSON.stringify(url === "/api/token" ? { token: "tk" } : artifact(1, { "index.html": page }))));
    const frame = await waitFor(() => view.root.querySelector<HTMLIFrameElement>("iframe.frame"), "viewer");
    const ctl = view.controller();
    const now = () => { const { commenting, notice } = ctl.state.get(); return { commenting, notice }; };
    // Held still, so that only `advance` moves the clock, and at a whole
    // number, so that its sums are exact.
    vi.spyOn(performance, "now").mockReturnValue(1_000);
    const clock = (globalThis as unknown as { claxTestClock: { advance(ms: number): number } }).claxTestClock;
    const advance = (ms: number) => { clock.advance(ms); };
    return { ctl, now, advance, win: frame.contentWindow! };
  };
  const ON = { commenting: true, notice: null };
  const FAILED = { commenting: false, notice: COMMENT_UNLOADED };

  it("goes off with the notice after the time a part may take, and a new press waits anew", async () => {
    const { ctl, now, advance } = await mount();
    for (let press = 0; press < 2; press++) {
      ctl.toggleComment();
      expect(now()).toEqual(ON);
      advance(PART_TIMEOUT_MS - 1);
      expect(now()).toEqual(ON);
      advance(1);
      expect(now()).toEqual(FAILED);
    }
  });

  it("counts only while the document is visible, whole again each time it is", async () => {
    const { ctl, now, advance } = await mount();
    ctl.toggleComment();
    advance(PART_TIMEOUT_MS - 1);
    turn("hidden");
    advance(PART_TIMEOUT_MS);
    turn("visible");
    advance(PART_TIMEOUT_MS - 1);
    expect(now()).toEqual(ON);
    advance(1);
    expect(now()).toEqual(FAILED);
  });

  it("says nothing once the page has greeted, or comment mode was turned off", async () => {
    const { ctl, now, advance, win } = await mount();
    ctl.toggleComment();
    ctl.toggleComment();
    advance(PART_TIMEOUT_MS);
    expect(now()).toEqual({ commenting: false, notice: null });
    ctl.toggleComment();
    fromFrame(win, { type: "clax:hello", artifact: ID, version: 1, file: "index.html" });
    await waitFor(() => ctl.gate.open, "the greeting");
    // Nor when the page has moved on since: the greeting ended the limit.
    ctl.gate.reset();
    advance(PART_TIMEOUT_MS);
    expect(now()).toEqual(ON);
  });
});
