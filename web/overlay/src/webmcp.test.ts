// The overlay's tools on each place a browser may offer WebMCP (tool-host.ts):
// `window.toolManager`, `document.modelContext`, `navigator.modelContext`.
import { render } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { settled } from "../../shell/src/test/settled";
import { PluginHost } from "../../sdk/src/plugin";
import { Session } from "./model";
import Overlay from "./Overlay.svelte";
import { classic } from "./plugins";
import { registerPageTools } from "./tool-host";
import { TOOL_NAMES } from "./webmcp";

interface Given { name: string; description?: string; inputSchema?: object; naturalLanguageProperties?: { description: string; inputSchema: object; outputSchema: object }; execute(i: object): Promise<unknown> }
const PLACES = { toolManager: [window, "toolManager"], document: [document, "modelContext"], navigator: [navigator, "modelContext"] } as const;
type Place = keyof typeof PLACES;
const put = (at: Place, value: object) => Object.defineProperty(PLACES[at][0], PLACES[at][1], { value, configurable: true });
/** Offers the API at `at`; what is registered and not yet removed. */
function offer(at: Place): Map<string, Given> {
  const tools = new Map<string, Given>();
  put(at, {
    registerTool: (t: Given, o: { signal: AbortSignal }) => new Promise((_, no) => {
      tools.set(t.name, t);
      o.signal.addEventListener("abort", () => { tools.delete(t.name); no(o.signal.reason); });
    }),
  });
  return tools;
}
afterEach(() => { for (const [o, k] of Object.values(PLACES)) delete (o as unknown as Record<string, unknown>)[k]; });

const mount = () => render(Overlay as never, {
  client: { myReports: async () => ({ reports: [], next: null }), badge: async () => ({ waiting: 0, report_ids: [] }) },
  doc: document, host: document.createElement("div"), externalId: "shop", capture: { supported: false }, plugins: new PluginHost(classic()),
  session: new Session({}), picker: () => ({ set: () => {}, areasOnly: () => {}, keyboard: () => {}, done: () => {}, destroy: () => {} }),
} as never);

describe("the overlay's tools", () => {
  it.each(["toolManager", "document", "navigator"] as const)("are registered where only %s has the API, and removed with the overlay", async at => {
    const tools = offer(at);
    const view = mount();
    await settled();
    expect(new Set(tools.keys())).toEqual(new Set(TOOL_NAMES));
    for (const t of tools.values()) {
      const said = at === "toolManager" ? t.naturalLanguageProperties! : t;
      expect(said.description).toBeTruthy();
      expect(said.inputSchema).toMatchObject({ type: "object" });
      if (at === "toolManager") expect(t.naturalLanguageProperties!.outputSchema).toEqual({ type: "object" });
    }
    expect(await tools.get("clax_report")!.execute({})).toMatchObject({ isError: true });
    view.unmount();
    expect(tools.size).toBe(0);
  });

  it("are none in a browser without the API", async () => {
    const view = mount();
    await settled();
    expect(() => view.unmount()).not.toThrow();
  });
});

describe("registerPageTools", () => {
  const tool = (name: string) => ({ name, description: name, inputSchema: { type: "object" }, execute: async () => ({}) });

  it("takes the tool manager first, then the document's, and passes over one that registers nothing", () => {
    const [manager, doc, nav] = [offer("toolManager"), offer("document"), offer("navigator")];
    registerPageTools(window, [tool("a")]);
    expect([manager.size, doc.size, nav.size]).toEqual([1, 0, 0]);
    put("toolManager", {});
    registerPageTools(window, [tool("b")]);
    expect([doc.size, nav.size]).toEqual([1, 0]);
    // The document's context only finds tools once the tool manager registers them.
    put("document", { getTools: async () => [] });
    registerPageTools(window, [tool("c")]);
    expect(nav.size).toBe(1);
  });

  it.each([
    ["throwing", (t: Given) => { if (t.name === "taken") throw new Error("taken"); }],
    ["rejecting", async (t: Given) => { if (t.name === "taken") throw new Error("taken"); }],
  ])("leaves a name already taken, refused by %s, alone, and unregisters by name where there is no signal", async (_how, registerTool) => {
    const unregisterTool = vi.fn();
    put("navigator", { registerTool, unregisterTool });
    const remove = registerPageTools(window, [tool("taken"), tool("mine")]);
    await settled();
    remove();
    expect(unregisterTool.mock.calls).toEqual([["mine"]]);
  });
});
