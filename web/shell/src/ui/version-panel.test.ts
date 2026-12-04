import { afterEach, describe, expect, it, vi } from "vitest";
import { type Component, flushSync, mount, unmount } from "svelte";
import type { CandidateBrief } from "../view/candidates-model";
import { settled } from "../test/settled";

// Whether the page runs in the Clax app, and who the hosted Clax says this browser is.
const host = vi.hoisted(() => ({ app: false, me: null as unknown }));
vi.mock("../transport", async orig => ({ ...(await orig<typeof import("../transport")>()), onHost: () => host.app }));
vi.mock("../api", async orig => ({ ...(await orig<typeof import("../api")>()), getToken: () => Promise.resolve(null) }));
vi.mock("../hosted/legal", () => ({ hostedMe: () => Promise.resolve(host.me) }));

const { default: VersionPanel } = await import("./VersionPanel.svelte");
const { inspectable, loadMoreMenu } = await import("./more-menu.svelte");

const ID = "7q3k9mzx2b4t";
const cand: CandidateBrief = {
  id: "c1", state: "checking", base: 3, version_n: null, reason: null, person: "*owner", created_at: "2026-12-03T10:00:00Z",
  settled_at: null, url: `/api/artifacts/${ID}/candidates/c1`, checks_done: 1, checks_total: 2, files_kept: true,
};
const mounted: (() => void)[] = [];
afterEach(() => { for (const u of mounted.splice(0)) u(); document.body.replaceChildren(); });

function panel(inspect: boolean): HTMLElement {
  const target = document.createElement("div");
  document.body.append(target);
  const props = { input: { versions: [], latest: 3, shown: 3, now: new Date(0), threads: [], numbers: new Map(), me: null, owner: true }, candidates: [cand], inspect, hrefFor: () => "#", onChoose: () => {}, onClose: () => {} };
  const m = mount(VersionPanel as unknown as Component<Record<string, unknown>>, { target, props });
  mounted.push(() => unmount(m));
  flushSync();
  return target;
}

describe("the version menu's proposed versions", () => {
  it("link to their checks in Inspect where this browser may open it", () => {
    const row = panel(true).querySelector(".vrow.cand")!;
    expect(row.querySelector("a")!.getAttribute("href")).toBe(`/inspect/${ID}?tab=checks&cand=c1`);
  });

  it("are plain lines where it may not", () => {
    const row = panel(false).querySelector(".vrow.cand")!;
    expect(row.querySelector("a")).toBeNull();
    expect(row.textContent).toContain("Proposed by you");
    expect(row.textContent).toContain("checking, 1 of 2 checks");
  });
});

describe("whether this browser may open Inspect", () => {
  it.each([
    ["a local daemon's browser", false, null, true],
    ["a hosted member", false, { person: { guest: false } }, true],
    ["a hosted link guest", false, { person: { guest: true } }, false],
    ["the Clax app", true, null, false],
  ])("%s", async (_, app, me, may) => {
    host.app = app as boolean;
    host.me = me;
    loadMoreMenu();
    await settled();
    expect(inspectable.current).toBe(may);
  });
});
