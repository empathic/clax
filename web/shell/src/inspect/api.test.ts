import { describe, expect, it } from "vitest";
import type { GalleryBoot } from "../view/gallery-boot";
import { Seeds, seededArtifact, seededRun } from "./api";

/** A bootstrap block with `fields` and their statuses. */
const block = (fields: Record<string, unknown>, status: Record<string, number>): GalleryBoot =>
  ({ v: 1, kind: "gallery", status, viewer: null, hosted: null, feedback: null, bot: null, inbox: null, ...fields }) as unknown as GalleryBoot;

describe("the Inspect page's answers from the bootstrap block", () => {
  it("gives each answer that reads once, and leaves a refusal, a failure and what it does not hold to the page to ask", () => {
    const a = { artifact: { id: "7q3k9mzx2b4t", title: "Totals" }, versions: [] };
    const s = new Seeds(block({ artifact: a, permissions: null, runs: null }, { artifact: 200, permissions: 403, runs: 503 }));
    expect(seededArtifact(s)).toEqual(a);
    expect(seededArtifact(s)).toBeNull();
    expect(s.take("permissions")).toBeUndefined();
    expect(s.take("runs")).toBeUndefined();
    expect(s.take("collections")).toBeUndefined();
  });

  it("holds none of a gallery field, and none after `drop`", () => {
    const s = new Seeds(block({ artifacts: { artifacts: [] }, collections: { collections: [] } }, { artifacts: 200, collections: 200 }));
    expect(new Seeds(null).take("artifact")).toBeUndefined();
    s.drop();
    expect(s.take("collections")).toBeUndefined();
  });

  it("leaves a refused run to its feed, which asks and says why", () => {
    expect(seededRun(new Seeds(block({ run: null }, { run: 404 })))).toBeNull();
    expect(seededRun(new Seeds(block({ run: { id: "r1" } }, { run: 200 })))).toEqual({ id: "r1" });
  });
});
