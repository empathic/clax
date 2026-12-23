import { beforeAll, describe, expect, it, vi } from "vitest";
import { requests } from "../src/parts-static";

// The bridge on a page that declares `clax@1.1`, opened on its site:
// `clax.pack(name)` reads the pack from the page's own site at the page's
// version, by the `pack` part. The bridge loads once and every test shares it.
type Clax = { contract: string; pack(name: unknown): Promise<unknown> };
const clax = () => (window as unknown as { clax: Clax }).clax;

beforeAll(async () => {
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "3"; script.dataset.contract = "clax@1.1"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
});

describe("clax.pack on a clax@1.1 page", () => {
  it("is a root member, loading nothing until called", () => {
    expect(clax().contract).toBe("clax@1.1");
    expect(typeof clax().pack).toBe("function");
    expect(Object.keys(clax())).toContain("pack");
    expect(requests).toEqual([]);
  });

  it("resolves from the site's description of the pack at the page's version, memoised, null for no pack", async () => {
    const urls: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      urls.push(url);
      return new Response(JSON.stringify({ error: { code: "not_found", message: "no such pack" } }), { status: 404 });
    }));
    try {
      const p = clax().pack("board");
      expect(clax().pack("board")).toBe(p);
      await expect(p).resolves.toBeNull();
      await expect(clax().pack(42)).resolves.toBeNull();
      expect(requests).toContain("pack");
      expect(urls).toEqual([`${location.origin}/_clax/api/packs/board?version=3`]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
