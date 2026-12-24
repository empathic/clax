import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PART_TIMEOUT_MS } from "../src/part-loader";
import { requests } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// Comment mode turned on while the document is still parsing: its part waits
// for the parse (bridge-parse-gate.test.ts), and the viewer hears if that
// takes longer than a load may.
type Msg = { type: string; part?: string };
const posted: Msg[] = [];
const shell = { postMessage: (m: Msg) => { posted.push(m); } };
const setReadyState = (state: DocumentReadyState) => Object.defineProperty(document, "readyState", { value: state, configurable: true });
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const mode = (on: boolean) => send({ type: "clax:comment-mode", on, ...(on ? { press: true } : {}) });
const failures = () => posted.filter(m => m.type === "clax:degraded" && m.part === "comment").length;
const advance = (ms: number) => vi.advanceTimersByTimeAsync(ms);
let visibility = "visible";
const turn = (v: "hidden" | "visible") => { visibility = v; document.dispatchEvent(new Event("visibilitychange")); };

beforeAll(async () => {
  // Before the bridge loads, as it keeps the timers it finds then.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  Object.defineProperty(document, "visibilityState", { get: () => visibility, configurable: true });
  Object.defineProperty(window, "parent", { value: shell, configurable: true });
  setReadyState("loading");
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "1"; script.dataset.contract = "0.2.61"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.head.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
  send({ type: "clax:welcome", mode: "view" });
});
afterAll(() => { vi.useRealTimers(); });

describe("comment mode turned on while the page parses", () => {
  it("is reported as failed once it has waited as long as a load may, for each press", async () => {
    for (const n of [1, 2]) {
      mode(true);
      await advance(PART_TIMEOUT_MS - 1);
      expect(failures()).toBe(n - 1);
      await advance(1);
      expect(failures()).toBe(n);
      // The shell's answer to the report.
      mode(false);
    }
    // Turned off in time, nothing failed.
    mode(true);
    mode(false);
    await advance(PART_TIMEOUT_MS);
    expect(failures()).toBe(2);
    expect(requests).toEqual([]);
  });

  it("waits only while the page shows, whole again each time it does", async () => {
    const before = failures();
    mode(true);
    await advance(PART_TIMEOUT_MS - 1);
    turn("hidden");
    await advance(PART_TIMEOUT_MS);
    turn("visible");
    await advance(PART_TIMEOUT_MS - 1);
    expect(failures()).toBe(before);
    await advance(1);
    expect(failures()).toBe(before + 1);
    mode(false);
  });

  it("comes on when the parse ends in time, with nothing reported then or later", async () => {
    const before = failures();
    mode(true);
    await advance(PART_TIMEOUT_MS - 1);
    setReadyState("interactive");
    document.dispatchEvent(new Event("readystatechange"));
    await vi.waitFor(() => expect(document.documentElement.style.cursor).toBe("crosshair"));
    await advance(PART_TIMEOUT_MS);
    expect(failures()).toBe(before);
  });
});
