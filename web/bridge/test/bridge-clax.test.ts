import { beforeAll, describe, expect, it, vi } from "vitest";
import { requests } from "../src/parts-static";

// The bridge on a page that declares `clax@1.0`, opened on its site: it
// installs window.clax, and no window.claude. window.clax is defined
// non-configurable, so the bridge loads once and every test shares it.
type Ns = Record<string, (...a: unknown[]) => unknown> & { available: Promise<boolean>; version: string | null };
const clax = () => (window as unknown as { clax: Record<string, unknown> & { contract: string; assetUrl(id: string): string } }).clax;
const ns = (name: string) => clax()[name] as Ns;

beforeAll(async () => {
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "2"; script.dataset.contract = "clax@1.0"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
});

describe("the bridge on a clax@1.0 page", () => {
  it("installs window.clax under the declared root, frozen, and no window.claude", () => {
    expect("claude" in window).toBe(false);
    expect(Object.isFrozen(clax())).toBe(true);
    expect(clax().contract).toBe("clax@1.0");
    expect(() => { (window as unknown as { clax: unknown }).clax = {}; }).toThrow();
    expect(clax().assetUrl("01J9ZZZZZZZZZZZZZZZZZZZZZZ")).toBe(`${location.origin}/_clax/blob/01J9ZZZZZZZZZZZZZZZZZZZZZZ`);
  });

  it("answers its origin's capabilities from the site at the declared version, and the shell's as unavailable", async () => {
    vi.stubGlobal("fetch", vi.fn(async (url: string) => new Response(JSON.stringify(url.endsWith("/artifact")
      ? { artifact: { capabilities: { db: { version: "1.0" }, room: {} } } }
      : { kind: "visitor", id: "v_00000000000000000000aa", level: "public", can_edit: false }))));
    try {
      expect(requests).toEqual([]);
      expect(await ns("db").available).toBe(true);
      expect(ns("db").version).toBe("1.0");
      expect(await ns("user").available).toBe(true);
      expect(ns("user").version).toBe("1.0");
      expect(await ns("assets").available).toBe(false);
      // Unframed, there is no shell: its capabilities are unavailable, and no part loads for them.
      expect(await ns("net").available).toBe(false);
      await expect(ns("net").fetch("https://example.com")).rejects.toMatchObject({ name: "HostError", code: "not_granted", retryable: false });
      expect(requests).toEqual(["origin"]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
