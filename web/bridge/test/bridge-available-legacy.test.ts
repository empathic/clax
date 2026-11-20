import { beforeAll, describe, expect, it } from "vitest";
import { settle } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// The bridge on a framed legacy page (contract 0.3.0), with a stand-in shell
// that answers each `clax:use` from what it serves now (`served`) and reports
// a change of it with `clax:available`. The page is never reloaded: what
// `claude.use(name)` resolves after the change is the new answer.
const claude = () => (window as unknown as { claude: { use(name: string): Promise<unknown> } }).claude;
const clax = () => (window as unknown as { clax: Record<string, unknown> }).clax;

const served = new Set<string>();
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const shell = {
  postMessage: (m: { type: string; id?: string; name?: string }) => {
    if (m.type !== "clax:use") return;
    const granted = served.has(m.name!);
    queueMicrotask(() => send({ type: "clax:use-result", id: m.id, granted, config: granted ? { hosts: ["api.clax.invalid"] } : null }));
  },
};
const change = (name: string, available: boolean) => {
  if (available) served.add(name); else served.delete(name);
  send({ type: "clax:available", name, available });
};

beforeAll(async () => {
  Object.defineProperty(window, "parent", { value: shell, configurable: true });
  const script = document.createElement("script");
  script.setAttribute("src", "/_clax/bridge.js?v=0123456789ab");
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "3"; script.dataset.contract = "0.3.0"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
  send({ type: "clax:welcome", mode: "view" });
});

describe("claude.use on a legacy page whose capability changes while it is open", () => {
  it("resolves the namespace after an approval, and null after its withdrawal", async () => {
    expect(await claude().use("net")).toBeNull();
    change("net", true);
    // Asked at once after the change, before onAvailable has fired.
    const after = claude().use("net");
    await settle();
    expect(await after).toBe(clax().net);
    expect(await claude().use("net")).toBe(clax().net);
    change("net", false);
    expect(await claude().use("net")).toBeNull();
  });
});
