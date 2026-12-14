import { beforeAll, describe, expect, it } from "vitest";
import { settle } from "../src/parts-static";
import { dispatchTrusted } from "./trusted";

// The bridge on a framed `clax@1.0` page, with a stand-in shell that answers
// each `clax:use` from what it serves now (`served`) and each `net.fetch`
// with a value. The shell reports a change of what it serves with
// `clax:available`; the page is never reloaded. The bridge loads once and
// every test shares it.
type Ns = Record<string, (...a: unknown[]) => Promise<unknown>> & { available: Promise<boolean>; version: string | null; onAvailable(cb: (a: boolean) => void): () => void };
const clax = () => (window as unknown as { clax: Record<string, unknown> }).clax;
const ns = (name: string) => clax()[name] as Ns;

const served = new Set<string>();
const uses: string[] = [];
const send = (data: unknown) => dispatchTrusted(window, new MessageEvent("message", { data, origin: location.origin, source: shell as unknown as Window }));
const shell = {
  postMessage: (m: { type: string; id?: string; name?: string; ns?: string; method?: string }) => {
    if (m.type === "clax:use") {
      uses.push(m.name!);
      const granted = served.has(m.name!);
      queueMicrotask(() => send({ type: "clax:use-result", id: m.id, granted, config: granted ? { hosts: ["api.clax.invalid"] } : null }));
    }
    if (m.type === "clax:call") queueMicrotask(() => send({ type: "clax:call-result", id: m.id, ok: true, value: { url: "https://api.clax.invalid/x", status: 200, headers: {}, body: `${m.ns}.${m.method}` } }));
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
  script.dataset.artifact = "7q3k9mzx2b4t"; script.dataset.version = "3"; script.dataset.contract = "clax@1.0"; script.dataset.file = "index.html"; script.dataset.origin = location.origin;
  document.body.appendChild(script);
  Object.defineProperty(document, "currentScript", { value: script, configurable: true });
  await import("../src/bridge");
  send({ type: "clax:welcome", mode: "view" });
});

describe("a capability approved while the page is open", () => {
  it("fires onAvailable(true) once the new grant resolves, and available, read again, resolves true", async () => {
    const seen: boolean[] = [];
    ns("net").onAvailable(a => seen.push(a));
    const before = ns("net").available;
    expect(await before).toBe(false);
    await expect(ns("net").fetch("https://api.clax.invalid/x")).rejects.toMatchObject({ name: "HostError", code: "not_granted" });
    expect(uses).toEqual(["net"]);

    change("net", true);
    await settle();
    await expect.poll(() => seen).toEqual([true]);
    // A promise per state: the one read before the change still says false.
    expect(await before).toBe(false);
    expect(await ns("net").available).toBe(true);
    expect(ns("net").version).toBe("1.0");
    // The shell was asked again: the bridge's grant for net was dropped.
    expect(uses).toEqual(["net", "net"]);
    expect(await ((await ns("net").fetch("https://api.clax.invalid/x")) as Response).text()).toBe("net.fetch");
  });

  it("is withdrawn: onAvailable(false) fires, available resolves false, and the next call rejects not_granted", async () => {
    const seen: boolean[] = [];
    const stop = ns("net").onAvailable(a => seen.push(a));
    expect(await ns("net").available).toBe(true);
    change("net", false);
    expect(seen).toEqual([false]);
    expect(await ns("net").available).toBe(false);
    expect(ns("net").version).toBeNull();
    await expect(ns("net").fetch("https://api.clax.invalid/x")).rejects.toMatchObject({ name: "HostError", code: "not_granted", retryable: false });
    stop();
  });

  it("asks nothing for a capability the page never asked about", async () => {
    const asked = uses.length;
    change("shell", true);
    change("shell", false);
    await settle();
    expect(uses.length).toBe(asked);
  });
});
