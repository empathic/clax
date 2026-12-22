import { afterEach, describe, expect, it } from "vitest";
import { type Component, flushSync, mount, unmount } from "svelte";
import type { CandidateBrief } from "../view/candidates-model";

const { default: VersionPanel } = await import("./VersionPanel.svelte");

const ID = "7q3k9mzx2b4t";
const cand: CandidateBrief = {
  id: "c1", state: "checking", base: 3, version_n: null, reason: null, person: "*owner", created_at: "2026-12-03T10:00:00Z",
  settled_at: null, url: `/api/artifacts/${ID}/candidates/c1`, checks_done: 1, checks_total: 2, files_kept: true,
};
const mounted: (() => void)[] = [];
afterEach(() => { for (const u of mounted.splice(0)) u(); document.body.replaceChildren(); });

function panel(candidates: CandidateBrief[]): HTMLElement {
  const target = document.createElement("div");
  document.body.append(target);
  const props = { input: { versions: [], latest: 3, shown: 3, now: new Date(0), threads: [], numbers: new Map(), me: null, owner: true }, candidates, hrefFor: () => "#", onChoose: () => {}, onClose: () => {} };
  const m = mount(VersionPanel as unknown as Component<Record<string, unknown>>, { target, props });
  mounted.push(() => unmount(m));
  flushSync();
  return target;
}

describe("the version menu's proposed versions", () => {
  it("show above the versions, who proposed them and their checks", () => {
    const row = panel([cand]).querySelector(".vrow.cand")!;
    expect(row.textContent).toContain("Proposed by you");
    expect(row.textContent).toContain("on v3");
    expect(row.textContent).toContain("checking, 1 of 2 checks");
  });

  it("show a refused one with the check that refused it", () => {
    const refused: CandidateBrief = { ...cand, state: "refused", reason: "check_failed", refused_by: "links:index.html", settled_at: "2026-12-03T10:01:00Z" };
    const row = panel([refused]).querySelector(".vrow.cand.refused")!;
    expect(row.textContent).toContain("not published: a check failed (links:index.html)");
  });

  it("show none when there are none", () => {
    expect(panel([]).querySelector(".vrow.cand")).toBeNull();
  });
});
