// A Clax page opened at its own address: its Report is a link to Clax's
// report page, naming only what is on show.
import { afterEach, describe, expect, it, vi } from "vitest";
import { definePlugin, PLUGIN_API_VERSION } from "../../sdk/src/plugin";
import { CARRIER_ATTR, install, type Registry, type Snippet } from "./loader";
import { PAGE_AUTH } from "./page-relay";
import { rawPageOf, reportPageUrl } from "./raw-page";

const INSTANCE = "https://clax.example";
const AID = "dwk4qx5764r0";

function bridge(data: Record<string, string> = {}, src = `${INSTANCE}/_clax/bridge.js?v=1`) {
  const tag = document.createElement("script");
  tag.type = "text/plain";
  tag.src = src;
  Object.assign(tag.dataset, { artifact: AID, version: "6", file: "index.html", ...data });
  document.head.append(tag);
}
const mount = vi.fn();
const registry = new Proxy({} as Registry, { get: (_, k: string) => async () => definePlugin({ name: k, version: "1", apiVersion: PLUGIN_API_VERSION, capabilities: [], contributes: {} }) });
const snippet = (over: Partial<Snippet> = {}): Snippet => ({ instance: INSTANCE, container: "q1", auth: PAGE_AUTH, fetchContainer: async () => null, registry, mount, ...over });
const link = () => document.querySelector("feedback-overlay")?.shadowRoot?.querySelector("a") ?? null;

let installed: Awaited<ReturnType<typeof install>> | null = null;
afterEach(() => {
  installed?.uninstall(); installed = null;
  document.head.querySelectorAll("script").forEach(s => s.remove());
  document.documentElement.removeAttribute(CARRIER_ATTR);
  history.replaceState(null, "", "/");
  mount.mockReset(); localStorage.clear();
});

describe("rawPageOf", () => {
  it("reads the artifact, version and file from this instance's own bridge tag", () => {
    expect(rawPageOf(window, INSTANCE)).toBeNull();
    bridge({}, "https://other.example/_clax/bridge.js");
    expect(rawPageOf(window, INSTANCE)).toBeNull();
    bridge();
    expect(rawPageOf(window, INSTANCE)).toEqual({ artifact: AID, version: "6", file: "index.html" });
  });
  it("is none in a frame, where the shell relays", () => {
    bridge();
    expect(rawPageOf({ parent: {}, document } as unknown as Window, INSTANCE)).toBeNull();
  });
  it("names them in the report page's address, escaped", () => {
    expect(reportPageUrl(INSTANCE, { artifact: AID, version: "6", file: "index.html" })).toBe(`${INSTANCE}/report/${AID}?v=6`);
    expect(reportPageUrl(INSTANCE, { artifact: "../a", version: "6&x", file: "a b/two.html" })).toBe(`${INSTANCE}/report/..%2Fa?v=6%26x&file=a+b%2Ftwo.html`);
  });
});

describe("install on a raw page", () => {
  it("shows a link that opens the report page in a new tab with no opener, and loads no composer", async () => {
    bridge();
    installed = await install(snippet());
    expect(mount).not.toHaveBeenCalled();
    expect(installed.plugins).toEqual([]);
    const a = link()!;
    expect([a.href, a.target, a.rel, a.getAttribute("aria-label")]).toEqual([`${INSTANCE}/report/${AID}?v=6`, "_blank", "noopener noreferrer", "Report (opens a new tab)"]);
    installed.uninstall();
    expect(link()).toBeNull();
  });
  it("follows the link for the key and a pushed report, launcher or not, but never for a ?feedback= address", async () => {
    history.replaceState(null, "", "/?feedback=report");
    bridge();
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    installed = await install(snippet({ site: { entry: { launcher: false, key: "f" } } }));
    expect(link()!.getRootNode()).toHaveProperty("host.hidden", true);
    expect(click).not.toHaveBeenCalled();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "f" }));
    installed.push(["report"]);
    expect(click).toHaveBeenCalledTimes(2);
    click.mockRestore();
  });
  it("shows nothing with Clax off", async () => {
    bridge();
    installed = await install(snippet({ site: { enabled: false } }));
    expect(link()).toBeNull();
  });
  it("leaves a site with a token route of its own as it was", async () => {
    bridge();
    installed = await install(snippet({ auth: "https://site.example/token" }));
    expect(link()).toBeNull();
    expect(mount).toHaveBeenCalledOnce();
  });
});
