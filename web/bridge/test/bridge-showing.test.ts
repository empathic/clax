import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PART_TIMEOUT_MS, TRY_AGAIN_MS } from "../src/part-loader";
import { failParts, hangParts, requests } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// When the bridge counts the page as showing, for the limit and the further
// tries of a part's load: by the document's visibility, or always once the
// shell's welcome says it is the Clax app's, whose WebView may call the page
// hidden from its load on.
type Msg = { type: string; part?: string };
const posted: Msg[] = [];
const shell = { postMessage: (m: Msg) => { posted.push(m); } };
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const failures = () => posted.filter(m => m.type === "clax:degraded" && m.part === "comment").length;
const asked = () => requests.filter(r => r === "comment").length;
const press = () => { send({ type: "clax:comment-mode", on: false }); send({ type: "clax:comment-mode", on: true, press: true }); };
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
const TRIES = TRY_AGAIN_MS.length + 1;
let visibility = "hidden";
const turn = (v: "hidden" | "visible") => { visibility = v; document.dispatchEvent(new Event("visibilitychange")); };

beforeAll(async () => {
  // Before the bridge loads, as it keeps the timers it finds then. The clock
  // the backoff reads is held still: only a press loads a failed part again.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.spyOn(performance, "now").mockReturnValue(1_000);
  Object.defineProperty(document, "visibilityState", { get: () => visibility, configurable: true });
  Object.defineProperty(window, "parent", { value: shell, configurable: true });
  document.body.innerHTML = `<h2 id="h">Goals</h2>`;
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "1"; script.dataset.contract = "0.2.61"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.head.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  failParts(["comment"]);
  await import("../src/bridge");
});
afterAll(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

describe("a part's load in a page the document calls hidden", () => {
  it("goes on once a second welcome says it is the app's: the further tries run, and the failure is reported", async () => {
    send({ type: "clax:welcome", mode: "view" });
    await advance(PART_TIMEOUT_MS);
    expect(asked()).toBe(1);
    expect(failures()).toBe(0);
    send({ type: "clax:welcome", mode: "view", app: true });
    await advance(TRY_AGAIN_MS.reduce((a, b) => a + b, 1));
    expect(asked()).toBe(TRIES);
    expect(failures()).toBe(1);
  });

  it("has its limit from the second welcome on when it hangs", async () => {
    failParts([]);
    hangParts(["comment"]);
    const before = [asked(), failures()];
    send({ type: "clax:welcome", mode: "view" });
    press();
    await advance(PART_TIMEOUT_MS);
    expect([asked(), failures()]).toEqual([before[0] + 1, before[1]]);
    send({ type: "clax:welcome", mode: "comment", app: true });
    await advance(PART_TIMEOUT_MS - 1);
    expect(failures()).toBe(before[1]);
    await advance(1);
    expect([asked(), failures()]).toEqual([before[0] + 1, before[1] + 1]);
  });

  it("has its limit all along in the app", async () => {
    failParts([]);
    hangParts(["comment"]);
    send({ type: "clax:welcome", mode: "view", app: true });
    turn("visible");
    const before = failures();
    press();
    // The document hides, which would stop the limit in a browser.
    turn("hidden");
    await advance(PART_TIMEOUT_MS);
    expect(failures()).toBe(before + 1);
  });

  it("has its limit in a browser only while the document is visible", async () => {
    failParts([]);
    hangParts(["comment"]);
    const before = failures();
    send({ type: "clax:welcome", mode: "view" });
    turn("visible");
    press();
    await advance(PART_TIMEOUT_MS - 1);
    turn("hidden");
    await advance(PART_TIMEOUT_MS);
    expect(failures()).toBe(before);
    turn("visible");
    await advance(PART_TIMEOUT_MS - 1);
    expect(failures()).toBe(before);
    await advance(1);
    expect(failures()).toBe(before + 1);
  });
});
