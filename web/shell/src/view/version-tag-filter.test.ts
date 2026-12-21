import { describe, expect, it } from "vitest";
import {
  NO_TAG,
  NO_TAG_LABEL,
  NO_VERSION_TAG_FILTER,
  VERSION_TAG_COLOURS,
  activeTagCount,
  filterVersionRows,
  isTagFilterActive,
  matchesVersionTags,
  normalizeVersionTagFilter,
  setTagChoice,
  tagChoiceOf,
  tagFacetSummary,
  toggleTagExclude,
  toggleTagInclude,
  versionFilterChips,
  versionFilterSummary,
  versionTagColour,
  versionTagOptions,
} from "./version-tag-filter";

describe("version-tag-filter", () => {
  const rows = [
    { n: 4, tags: ["Release", "demo"] },
    { n: 3, tags: ["release", "wip"] },
    { n: 2, tags: ["demo"] },
    { n: 1, tags: [] as string[] },
  ];

  it("normalizes case, trims blanks, sorts, and prefers exclude over include", () => {
    const f = normalizeVersionTagFilter({
      include: [" Release ", "demo", "RELEASE", "  ", "wip"],
      exclude: ["WIP", "alpha", ""],
    });
    expect(f).toEqual({ include: ["demo", "release"], exclude: ["alpha", "wip"] });
    expect(activeTagCount(f)).toBe(4);
    expect(isTagFilterActive(f)).toBe(true);
    expect(isTagFilterActive(NO_VERSION_TAG_FILTER)).toBe(false);
  });

  it("toggles include and exclude cleanly and switches between them", () => {
    let f = toggleTagInclude(NO_VERSION_TAG_FILTER, "Release");
    expect(tagChoiceOf(f, "release")).toBe("in");
    // Switching an included tag to excluded replaces it cleanly.
    f = toggleTagExclude(f, "release");
    expect(tagChoiceOf(f, "release")).toBe("out");
    expect(f).toEqual({ include: [], exclude: ["release"] });
    // Toggling exclude again removes it.
    f = toggleTagExclude(f, "RELEASE");
    expect(tagChoiceOf(f, "release")).toBeNull();
    expect(f).toEqual(NO_VERSION_TAG_FILTER);
    // Explicit setChoice supports tags that start with '-'.
    f = setTagChoice(NO_VERSION_TAG_FILTER, "-rc1", "in");
    expect(tagChoiceOf(f, "-rc1")).toBe("in");
    expect(matchesVersionTags(f, ["-rc1"])).toBe(true);
    expect(matchesVersionTags(f, ["rc1"])).toBe(false);
  });

  it("filters rows by include (any), exclude (none), and No tags", () => {
    // Include single tag (case-insensitive).
    expect(filterVersionRows(rows, toggleTagInclude(NO_VERSION_TAG_FILTER, "release")).map(r => r.n)).toEqual([4, 3]);
    // Include multiple tags matches ANY included.
    let f = toggleTagInclude(NO_VERSION_TAG_FILTER, "release");
    f = toggleTagInclude(f, "demo");
    expect(filterVersionRows(rows, f).map(r => r.n)).toEqual([4, 3, 2]);
    // Adding an exclusion removes versions carrying it.
    f = toggleTagExclude(f, "wip");
    expect(filterVersionRows(rows, f).map(r => r.n)).toEqual([4, 2]);
    // Including NO_TAG selects untagged versions.
    expect(filterVersionRows(rows, toggleTagInclude(NO_VERSION_TAG_FILTER, NO_TAG)).map(r => r.n)).toEqual([1]);
    // Excluding NO_TAG selects only tagged versions.
    expect(filterVersionRows(rows, toggleTagExclude(NO_VERSION_TAG_FILTER, NO_TAG)).map(r => r.n)).toEqual([4, 3, 2]);
  });

  it("computes sorted options with counts, preserves 0-count chosen values, and builds chips and summaries", () => {
    let f = toggleTagInclude(NO_VERSION_TAG_FILTER, "release");
    f = toggleTagExclude(f, "wip");
    f = toggleTagInclude(f, "gone");

    const opts = versionTagOptions(rows, f);
    // Counts: demo=2, release=2 (Release first seen), no:tag=1, wip=1, gone=0.
    expect(opts.map(o => [o.value, o.label, o.count, o.selected, o.excluded])).toEqual([
      ["demo", "demo", 2, false, false],
      ["release", "Release", 2, true, false],
      [NO_TAG, NO_TAG_LABEL, 1, false, false],
      ["wip", "wip", 1, false, true],
      ["gone", "gone", 0, true, false],
    ]);
    expect(opts.find(o => o.value === NO_TAG)?.colour).toBeNull();
    expect(VERSION_TAG_COLOURS).toContain(opts.find(o => o.value === "release")?.colour);

    const chips = versionFilterChips(f, opts);
    expect(chips.map(c => ({ value: c.value, excluded: c.excluded, text: c.text }))).toEqual([
      { value: "gone", excluded: false, text: "Tag: gone" },
      { value: "release", excluded: false, text: "Tag: Release" },
      { value: "wip", excluded: true, text: "Tag: not wip" },
    ]);
    expect(tagFacetSummary(f, opts)).toBe("Tag: gone, Release, not wip");
    expect(tagFacetSummary(NO_VERSION_TAG_FILTER, opts)).toBe("Tag");
    expect(versionFilterSummary(2, 4, true)).toBe("Showing 2 of 4 versions");
    expect(versionFilterSummary(1, 1, true, "snapshot")).toBe("Showing 1 of 1 snapshot");
    expect(versionFilterSummary(4, 4, false)).toBe("");
  });

  it("maps version tags deterministically to Clax palette colours regardless of case", () => {
    const a = versionTagColour("Release");
    const b = versionTagColour("  release ");
    expect(a).toBe(b);
    expect(VERSION_TAG_COLOURS).toContain(a);
  });
});
