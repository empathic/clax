// The stage island shows the packs' approval bar only to a viewer the daemon
// says may approve, and only for a current version that carries packs/; it
// reads the packs again on each `permissions` event, and its Review opens
// the pack's dialog at the stage's root.
import { afterEach, describe, expect, it, vi } from "vitest";
import { freshModules } from "./test/modules";
import { HASH1, packView, packsAnswer } from "./test/packs";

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

describe("the packs' approval bar", () => {
  it("names the packs that wait to a viewer who may approve, and Review opens the dialog", async () => {
    const { m, flush } = await stage();
    const bar = await vi.waitFor(() => { const b = m.root.querySelector("[data-pack-bar]"); expect(b).not.toBeNull(); return b!; });
    expect(bar.textContent).toContain("v4 asks for: ClaxBot pack “board”");
    flush(() => bar.querySelector("button")!.click());
    const dialog = await vi.waitFor(() => { const d = m.root.querySelector("[data-pack=board]"); expect(d).not.toBeNull(); return d!; });
    expect(dialog.querySelector("[data-hash]")!.textContent).toBe(HASH1);
    // The dialog sits at the stage's root, outside the foot, whose pointer events are off.
    expect(dialog.closest(".stage-foot")).toBeNull();
    m.unmount();
  });

  it("shows a viewer who may not approve no control, and asks the daemon nothing", async () => {
    const { m, calls } = await stage({ may_approve: false });
    await vi.dynamicImportSettled();
    expect(m.root.querySelector("[data-pack-bar]")).toBeNull();
    expect(reads(calls)).toBe(0);
    m.unmount();
  });

  it("asks nothing for a version that carries no packs/", async () => {
    const { m, calls } = await stage({ files: { "index.html": {} } });
    await vi.dynamicImportSettled();
    expect(reads(calls)).toBe(0);
    m.unmount();
  });

  it("reads the packs again on a permissions event", async () => {
    const { m, calls, state } = await stage();
    await vi.waitFor(() => expect(reads(calls)).toBe(1));
    state.set(s => ({ permissionsSeen: s.permissionsSeen + 1 }));
    await vi.waitFor(() => expect(reads(calls)).toBe(2));
    m.unmount();
  });

  it("names no pack that is in force", async () => {
    vi.resetModules();
    const { PackReview } = await import("./ui/pack-review.svelte");
    const r = new PackReview("a");
    r.view = packsAnswer([packView({ state: "in_force", in_force: HASH1 })]);
    expect(r.barPacks).toEqual([]);
  });
});
