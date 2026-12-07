import { describe, expect, it } from "vitest";
import type { Version } from "../api";
import { versionRows } from "./version-rows";

const v = (n: number, over: Partial<Version> = {}): Version => ({
  artifact_id: "7q3k9mzx2b4t",
  n,
  label: null,
  created_at: "2026-10-01T12:00:00Z",
  files: {},
  ...over,
});

describe("versionRows", () => {
  it("carries each version's tags and prefers live versionTags overrides", () => {
    const rows = versionRows({
      versions: [
        v(1, { tags: ["alpha"] }),
        v(2, { tags: ["v1.0", "demo"] }),
        v(3),
      ],
      latest: 3,
      shown: 3,
      now: new Date("2026-10-01T12:05:00Z"),
      threads: [],
      numbers: new Map(),
      me: null,
      versionTags: { 2: ["v1.0", "shipped"], 3: ["latest"] },
    });
    expect(rows.map(r => [r.n, r.tags])).toEqual([
      [3, ["latest"]],
      [2, ["v1.0", "shipped"]],
      [1, ["alpha"]],
    ]);
  });

  it("defaults tags to an empty list when absent", () => {
    const rows = versionRows({
      versions: [v(1)],
      latest: 1,
      shown: 1,
      now: new Date("2026-10-01T12:05:00Z"),
      threads: [],
      numbers: new Map(),
      me: null,
    });
    expect(rows[0].tags).toEqual([]);
  });
});
