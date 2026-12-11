import { beforeAll, describe, expect, it, vi } from "vitest";

// A legacy page (its bridge tag names no contract) whose own window.clax is
// defined before the bridge runs: the page's definition stays, the bridge
// warns, and window.claude is installed as before.
const mine = Object.freeze({ mine: true });
let warn: ReturnType<typeof vi.spyOn>;

beforeAll(async () => {
  Object.defineProperty(window, "clax", { value: mine, configurable: false, writable: false, enumerable: true });
  warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "1"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
});

describe("a page that defines window.clax itself", () => {
  it("keeps its own, with a warning, and gets window.claude", async () => {
    expect((window as unknown as { clax: unknown }).clax).toBe(mine);
    expect(warn).toHaveBeenCalledWith("clax: could not install window.clax", expect.anything());
    const claude = (window as unknown as { claude: { use(n: string): Promise<unknown> } }).claude;
    expect(typeof claude.use).toBe("function");
    await expect(claude.use("nonsense")).resolves.toBeNull();
  });
});
