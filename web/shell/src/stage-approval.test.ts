// The stage island's approval bar names a clax the version waits to frame
// by its ID until it is read, then by its title; its dialog says when that
// clax does not let this one show it.
import { afterEach, expect, it, vi } from "vitest";
import { freshModules } from "./test/modules";

afterEach(async () => { (await import("./caps/gesture")).unwatchShell(); vi.unstubAllGlobals(); await freshModules(); });

it("the bar names a clax waiting to be framed by its title once it is read, and the dialog says it does not let this one show it", async () => {
  vi.resetModules();
  let release!: () => void;
  const held = new Promise<void>(r => { release = r; });
  const urls: string[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    urls.push(url);
    if (url === "/api/artifacts/8r4m0nay3c5v") { await held; return new Response(JSON.stringify({ artifact: { title: "Budget", capabilities_in_force: {} }, versions: [] })); }
    if (url.startsWith("/api/artifacts/")) return new Response(JSON.stringify({ error: { code: "not_found", message: "no" } }), { status: 404 });
    return new Response(JSON.stringify({ token: null }));
  }));
  const { default: StageIsland } = await import("./ui/StageIsland.svelte");
  const { flush, mount } = await import("./test/svelte");
  const { Store } = await import("./view/store");
  const state = new Store({
    pinnedVersion: null, startFile: "index.html", data: { artifact: { id: "a" }, versions: [] }, error: null, origin: null, newer: null, deleted: false,
    commenting: false, panel: false, narrow: false, threads: [], resolved: {}, draft: null, selected: null, hovered: null, busy: 0, notice: null, hint: null,
    me: null, ask: null, file: "index.html", sheet: null, drafts: [], showDraft: null, draftChanged: null, tags: null,
  });
  const pending = { version: 2, capabilities: [], hosts: [], frames: ["8r4m0nay3c5v", "7q3k9mzx2b4t"], declaration_sha256: "a".repeat(64) };
  const ctl = {
    id: "a", state, shown: () => 2, latest: () => 2, missing: () => null, pending: () => pending, here: () => "/", openPin() {}, hover() {},
  };
  const m = mount(StageIsland, { ctl } as never);
  const bar = () => m.root.querySelector("[data-approval-bar] span")?.textContent;
  expect(bar()).toBe("v2 asks for: other claxen (8r4m0nay3c5v, 7q3k9mzx2b4t)");
  release();
  await vi.waitFor(() => { flush(); expect(bar()).toBe("v2 asks for: other claxen (“Budget” (8r4m0nay3c5v), 7q3k9mzx2b4t)"); });
  m.root.querySelector<HTMLButtonElement>("[data-approval-bar] button")!.click();
  flush();
  // Of the clax this viewer may not read, nothing.
  expect(document.querySelector("[data-testid=frame-closed]")!.textContent).toBe("“Budget” (8r4m0nay3c5v) does not yet let this clax show it, so its frame stays blocked. To change that, its maker or their agent must publish it with this clax's ID in frame.share: a");
  expect(urls.filter(u => u.startsWith("/api/artifacts")).sort()).toEqual(["/api/artifacts/7q3k9mzx2b4t", "/api/artifacts/8r4m0nay3c5v"]);
  m.unmount();
});
