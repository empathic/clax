import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { takeLoad } from "../src/meta";
import { settle } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// The bridge of a page in a trusted host's frame (`data-load` on its tag),
// framed by a stand-in shell on the same host.
const LOAD = "AbC-12_3.x";
const posted: { m: { type: string; load?: string }; to: string }[] = [];
const shell = { postMessage: (m: { type: string }, to: string) => { posted.push({ m, to }); } };
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const script = document.createElement("script");

beforeAll(async () => {
  Object.defineProperty(window, "parent", { value: shell, configurable: true });
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "1"; script.dataset.contract = "0.2.61"; script.dataset.file = "index.html";
  script.dataset.origin = location.origin; script.dataset.load = LOAD;
  document.head.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
});

describe("a load's value", () => {
  it("is taken off the tag, and is not in the document or the page's meta", () => {
    expect(script.hasAttribute("data-load")).toBe(false);
    expect(document.documentElement.outerHTML).not.toContain(LOAD);
    expect(JSON.stringify((window as unknown as { __clax?: unknown }).__clax ?? null)).not.toContain(LOAD);
  });

  it("goes with every message, before the welcome and after it, to the page's own host", async () => {
    expect(posted.some(p => p.m.type === "clax:hello")).toBe(true);
    // The feedback overlay's calls (`pageRelay`), posted to the page's window.
    const overlay = (id: string, over: object = {}, source: unknown = window) => dispatchTrusted(window, new MessageEvent("message", {
      data: { type: "clax:call", id, ns: "reporter", method: "fetch", args: [{ path: id }], ...over }, origin: location.origin, source: source as Window,
    }));
    const calls = () => posted.filter(p => p.m.type === "clax:call").map(p => p.m);
    overlay("overlay:1");
    // Another window's, another capability's, and an id that is not the overlay's.
    overlay("overlay:2", {}, shell);
    overlay("overlay:3", { ns: "db" });
    overlay("c1");
    expect(calls()).toEqual([]);
    send({ type: "clax:welcome", mode: "view" });
    await settle();
    overlay("overlay:4");
    expect(calls()).toEqual(["overlay:1", "overlay:4"].map(id => ({ type: "clax:call", id, ns: "reporter", method: "fetch", args: [{ path: id }], load: LOAD })));
    send({ type: "clax:resolve-anchors", requestId: "r1", anchors: [] });
    await settle();
    send({ type: "clax:greet" });
    await settle();
    expect(posted.filter(p => p.m.type === "clax:hello").length).toBeGreaterThan(1);
    expect(posted.map(p => [p.m.load, p.to])).toEqual(posted.map(() => [LOAD, location.origin]));
  });

  it("is null for a tag without one", () => {
    expect(takeLoad(document.createElement("script"))).toBeNull();
    expect(takeLoad(null)).toBeNull();
  });
});

describe("a link out of the frame", () => {
  afterEach(() => { vi.restoreAllMocks(); document.body.replaceChildren(); });
  const click = (html: string) => {
    document.body.innerHTML = html;
    const e = new MouseEvent("click", { bubbles: true, cancelable: true, button: 0 });
    document.querySelector("a")!.dispatchEvent(e);
    return e.defaultPrevented;
  };

  it("opens in a new tab, unless the page's own handler took the click", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    expect(click(`<a href="https://example.com/x">x</a>`)).toBe(true);
    expect(open.mock.calls).toEqual([["https://example.com/x", "_blank", "noopener"]]);
    const own = (e: Event) => e.preventDefault();
    document.addEventListener("click", own);
    click(`<a href="https://example.com/y">y</a>`);
    document.removeEventListener("click", own);
    expect(open).toHaveBeenCalledTimes(1);
  });
});
