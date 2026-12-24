import { beforeAll, describe, expect, it, vi } from "vitest";
import { requests } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// The bridge in a frame of another site's page (one the artifact lets frame
// it, `frame.share`): the browser names that page's origin as its parent's
// (`location.ancestorOrigins`), which is none of the shell's. It behaves
// exactly as top-level: it tells the parent nothing, waits on no welcome,
// and answers the shell's capabilities as unavailable at once.
const posted: unknown[] = [];
const parentWin = { postMessage: (m: unknown) => { posted.push(m); } };
type Ns = Record<string, (...a: unknown[]) => unknown> & { available: Promise<boolean> };
const ns = (name: string) => (window as unknown as { clax: Record<string, Ns> }).clax[name];

beforeAll(async () => {
  Object.defineProperty(window, "parent", { value: parentWin, configurable: true });
  Object.defineProperty(window.location, "ancestorOrigins", { value: ["http://8r4m0nay3c5v.localhost:3000"], configurable: true });
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "1"; script.dataset.contract = "clax@1.0"; script.dataset.file = "index.html"; script.dataset.origin = "http://localhost:3000";
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
});

describe("the bridge framed by another site's page", () => {
  it("says nothing to its parent: no hello, no bye", () => {
    dispatchEvent(new PageTransitionEvent("pagehide", { persisted: false }));
    expect(posted).toEqual([]);
  });

  it("answers the shell's capabilities as unavailable at once, loading nothing for them, and its origin's from its site", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(url.endsWith("/artifact")
      ? { artifact: { capabilities: { db: {} } } }
      : { kind: "visitor", id: "v_00000000000000000000aa", level: "public", can_edit: false }))));
    try {
      // No timer runs: a wait on a welcome would never end here.
      expect(await ns("net").available).toBe(false);
      await expect(ns("net").fetch("https://example.com")).rejects.toMatchObject({ name: "HostError", code: "not_granted" });
      expect(await ns("sample").available).toBe(false);
      expect(requests).not.toContain("caps");
      vi.useRealTimers();
      expect(await ns("db").available).toBe(true);
      expect(posted).toEqual([]);
    } finally {
      vi.useRealTimers();
      vi.unstubAllGlobals();
    }
  });

  it("takes no order from its parent, even one posing as the shell at the shell's origin", async () => {
    dispatchTrusted(window, new MessageEvent("message", { data: { type: "clax:greet" }, origin: "http://localhost:3000", source: parentWin as unknown as Window }));
    dispatchTrusted(window, new MessageEvent("message", { data: { type: "clax:welcome", mode: "comment" }, origin: "http://localhost:3000", source: parentWin as unknown as Window }));
    await Promise.resolve();
    expect(posted).toEqual([]);
    expect(document.documentElement.style.cursor).toBe("");
  });
});
