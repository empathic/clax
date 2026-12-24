import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { TRY_AGAIN_MS } from "../src/part-loader";
import { failParts, requests } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// The bridge framed by a stand-in shell on a parsed page whose comment part
// cannot load at first: what a press of Comment (`clax:comment-mode` with
// `press`) does.
type Msg = { type: string; part?: string; requestId?: string };
const posted: Msg[] = [];
const shell = { postMessage: (m: Msg) => { posted.push(m); } };
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const failures = () => posted.filter(m => m.type === "clax:degraded" && m.part === "comment").length;
const asked = () => requests.filter(r => r === "comment").length;
const cursor = () => document.documentElement.style.cursor;
/** How many loads one failed attempt makes. */
const TRIES = TRY_AGAIN_MS.length + 1;
/** Runs the waits between an attempt's tries; the clock the backoff reads stays put. */
const pastTheTries = () => vi.advanceTimersByTimeAsync(TRY_AGAIN_MS.reduce((a, b) => a + b, 1));

beforeAll(async () => {
  // Before the bridge loads, as it keeps the timers it finds then. The clock
  // the backoff reads is held still, so the backoff never passes here.
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.spyOn(performance, "now").mockReturnValue(1_000);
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

describe("a press of Comment after the comment part failed", () => {
  it("loads it again inside the backoff, reports a further failure, and turns comment mode on once it loads", async () => {
    send({ type: "clax:welcome", mode: "view" });
    await pastTheTries();
    expect(asked()).toBe(TRIES);
    expect(failures()).toBe(1);
    // A need of the shell's own keeps to the backoff.
    send({ type: "clax:peers", peers: [] });
    await pastTheTries();
    expect(asked()).toBe(TRIES);
    expect(failures()).toBe(1);
    // So does comment mode turned on by no press (an older shell's message),
    // sent once the need before it has failed, so that it asks by itself.
    send({ type: "clax:comment-mode", on: true });
    await pastTheTries();
    send({ type: "clax:comment-mode", on: false });
    await pastTheTries();
    expect(asked()).toBe(TRIES);
    expect(failures()).toBe(1);
    // The viewer's press does not, and its failure is reported too.
    send({ type: "clax:comment-mode", on: true, press: true });
    await pastTheTries();
    expect(asked()).toBe(2 * TRIES);
    expect(failures()).toBe(2);
    send({ type: "clax:comment-mode", on: false });
    // Pressed off again while it loads: a failure is still reported, once.
    send({ type: "clax:comment-mode", on: true, press: true });
    send({ type: "clax:comment-mode", on: false });
    await pastTheTries();
    expect(asked()).toBe(3 * TRIES);
    expect(failures()).toBe(3);
    // And a load that ends well leaves comment mode off, until the next press.
    failParts([]);
    send({ type: "clax:comment-mode", on: true, press: true });
    send({ type: "clax:comment-mode", on: false });
    send({ type: "clax:resolve-anchors", requestId: "loaded", anchors: [] });
    await vi.waitFor(() => expect(posted.some(m => m.type === "clax:anchors" && m.requestId === "loaded")).toBe(true));
    expect(cursor()).not.toBe("crosshair");
    send({ type: "clax:comment-mode", on: true, press: true });
    await vi.waitFor(() => expect(cursor()).toBe("crosshair"));
    expect(asked()).toBe(3 * TRIES + 1);
    expect(failures()).toBe(3);
  });
});
