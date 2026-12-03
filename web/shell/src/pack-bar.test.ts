// The stage island asks nobody about a clax's packs: a pack is in force
// once the version that carries it is current, so a viewer who may approve
// sees no packs' bar and no pack dialog, and the island reads no packs.
import { afterEach, describe, expect, it, vi } from "vitest";
import { freshModules } from "./test/modules";
import { packsAnswer } from "./test/packs";

afterEach(async () => { (await import("./caps/gesture")).unwatchShell(); vi.unstubAllGlobals(); document.body.replaceChildren(); await freshModules(); });

async function stage(over: { may_approve?: boolean; files?: Record<string, object> } = {}) {
  vi.resetModules();
  const calls: { method: string; url: string }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
    calls.push({ method: init.method ?? "GET", url });
    if (url === "/api/token") return new Response(JSON.stringify({ token: "tk" }));
    return new Response(JSON.stringify(url.endsWith("/pack-approvals") ? packsAnswer() : {}));
  }));
  const { default: StageIsland } = await import("./ui/StageIsland.svelte");
  const { flush, mount } = await import("./test/svelte");
  const { Store } = await import("./view/store");
  const files = over.files ?? { "index.html": {}, "packs/board/pack.json": {} };
  const state = new Store({
    pinnedVersion: null, startFile: "index.html", error: null, origin: "", newer: null, deleted: false,
    data: { artifact: { id: "a", title: "Board", current_version: 4, may_approve: over.may_approve ?? true }, versions: [{ n: 4, files }] },
    commenting: false, panel: false, narrow: false, threads: [], resolved: {}, draft: null, selected: null, hovered: null, busy: 0, notice: null, hint: null,
    me: null, ask: null, file: "index.html", sheet: null as "keys" | null, drafts: [], showDraft: null, draftChanged: null, tags: null, permissionsSeen: 0, working: [], looked: {},
  });
  const ctl = { id: "a", state, shown: () => 4, latest: () => 4, missing: () => null, pending: () => null, here: () => "/", openPin() {}, hover() {}, closeSheet() {}, sheetFailed() {} };
  const m = mount(StageIsland, { ctl } as never);
  return { m, calls, state, flush };
}
const reads = (calls: { method: string; url: string }[]) => calls.filter(c => c.method === "GET" && c.url === "/api/artifacts/a/pack-approvals").length;

describe("a clax's packs in the stage island", () => {
  it("shows a viewer who may approve no bar and no dialog for a version that carries packs/, and reads no packs", async () => {
    const { m, calls, state } = await stage();
    await vi.dynamicImportSettled();
    state.set(s => ({ permissionsSeen: s.permissionsSeen + 1 }));
    await vi.dynamicImportSettled();
    expect(m.root.querySelector("[data-pack-bar]")).toBeNull();
    expect(m.root.querySelector("[data-pack]")).toBeNull();
    expect(reads(calls)).toBe(0);
    m.unmount();
  });
});
