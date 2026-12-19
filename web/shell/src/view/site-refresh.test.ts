// A content frame's pass made again when its page wakes or comes back
// online (site-refresh.ts): timers do not run while the computer sleeps, so
// the wall clock says how old the pass is.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { REFRESH_GIVE_UP_MS, REFRESH_MS, SiteRefresh } from "./site-refresh";

const SITE = "http://abcdefghjkmn.localhost";
const MINUTE = 60 * 1000;

/** The hidden frames of background handshakes now in the document. */
const hiddenFrames = () => document.querySelectorAll("iframe.site-refresh").length;

/** The computer slept `ms`: the wall clock moved on, and no timer ran. */
function sleep(ms: number) {
  vi.setSystemTime(Date.now() + ms);
}

function visible(v: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { value: v, configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("SiteRefresh's wake", () => {
  let refresh: SiteRefresh;
  let asked: number;
  let made: number;

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    asked = 0;
    made = 0;
    refresh = new SiteRefresh({ origin: SITE, codeFor: async () => { asked++; return "c1"; }, onMade: () => { made++; } });
    refresh.start();
  });

  afterEach(() => {
    refresh.stop();
    for (const f of document.querySelectorAll("iframe.site-refresh")) f.remove();
    vi.useRealTimers();
  });

  it("makes the pass again once when the page is visible after an hour asleep, and starts its timer over from then", async () => {
    visible("hidden");
    sleep(60 * MINUTE);
    visible("visible");
    expect(hiddenFrames()).toBe(1);
    // The handshake that never lands is given up; the timer runs from then.
    await vi.advanceTimersByTimeAsync(REFRESH_GIVE_UP_MS);
    expect(hiddenFrames()).toBe(0);
    await vi.advanceTimersByTimeAsync(REFRESH_MS - 1000);
    expect(hiddenFrames()).toBe(0);
    await vi.advanceTimersByTimeAsync(1000);
    expect(hiddenFrames()).toBe(1);
  });

  it("makes none when the page is visible after ten minutes", () => {
    visible("hidden");
    sleep(10 * MINUTE);
    visible("visible");
    expect(hiddenFrames()).toBe(0);
  });

  it("makes it again once when the browser is online after an hour, and none after ten minutes", async () => {
    sleep(10 * MINUTE);
    dispatchEvent(new Event("online"));
    expect(hiddenFrames()).toBe(0);
    sleep(50 * MINUTE);
    dispatchEvent(new Event("online"));
    expect(hiddenFrames()).toBe(1);
  });

  it("makes it once for two wakes in a row, also once the first is given up", async () => {
    sleep(60 * MINUTE);
    visible("visible");
    dispatchEvent(new Event("online"));
    expect(hiddenFrames()).toBe(1);
    await vi.advanceTimersByTimeAsync(REFRESH_GIVE_UP_MS - 1000);
    visible("visible");
    expect(hiddenFrames()).toBe(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(hiddenFrames()).toBe(0);
    expect(asked).toBe(0);
    expect(made, "one given up made nothing").toBe(0);
  });

  it("does not count a pass made in the background as old, and says it was made", async () => {
    sleep(60 * MINUTE);
    visible("visible");
    const [frame] = document.querySelectorAll<HTMLIFrameElement>("iframe.site-refresh");
    // Its site posts its state; the code is redeemed and the frame loads.
    dispatchTrusted(window, new MessageEvent("message", {
      data: { type: "clax:site-state", state: "s1", next: "/_clax/healthz" },
      origin: SITE,
      source: frame.contentWindow,
    }));
    await vi.waitFor(() => expect(frame.src).toContain("code=c1"));
    expect(made).toBe(0);
    frame.dispatchEvent(new Event("load"));
    await vi.advanceTimersByTimeAsync(0);
    expect(hiddenFrames()).toBe(0);
    expect(made).toBe(1);
    sleep(40 * MINUTE);
    visible("visible");
    expect(hiddenFrames()).toBe(0);
  });

  it("listens no more once stopped", () => {
    refresh.stop();
    sleep(60 * MINUTE);
    visible("visible");
    dispatchEvent(new Event("online"));
    expect(hiddenFrames()).toBe(0);
  });
});
