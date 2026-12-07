import { describe, expect, it } from "vitest";
import { linkButtonLabel, linkCountsText, linkStateLabel, linkStateOf, notSentLabel } from "./link-model";
import type { Link } from "./publish-api";

const base: Link = {
  remote_id: "r_1",
  remote_name: "clax.example",
  origin: "https://clax.example",
  url: "https://clax.example/a/b1",
  pushed_n: 3,
  remote_n: 3,
  auto: false,
  behind: 0,
};

describe("link-model", () => {
  it("computes unified link state across versions and threads", () => {
    expect(linkStateOf({ ...base, state: "in_sync", versions_ahead: 0, versions_behind: 0, threads_ahead: 0, threads_behind: 0 }, 3)).toBe("in_sync");
    expect(linkStateOf({ ...base, versions_ahead: 0, versions_behind: 0, threads_ahead: 2, threads_behind: 0 }, 3)).toBe("ahead");
    expect(linkStateOf({ ...base, versions_ahead: 0, versions_behind: 1, threads_ahead: 0, threads_behind: 0 }, 3)).toBe("behind");
    expect(linkStateOf({ ...base, versions_ahead: 0, versions_behind: 0, threads_ahead: 0, threads_behind: 1 }, 3)).toBe("behind");
    expect(linkStateOf({ ...base, versions_ahead: 1, versions_behind: 0, threads_ahead: 0, threads_behind: 1 }, 4)).toBe("diverged");
    expect(linkStateOf({ ...base, versions_ahead: 0, versions_behind: 1, threads_ahead: 1, threads_behind: 0 }, 3)).toBe("diverged");
  });

  it("formats button labels prefixed with Linked and concise version/thread counts", () => {
    expect(linkStateLabel("in_sync")).toBe("In sync");
    expect(linkButtonLabel("in_sync")).toBe("Linked · In sync");
    expect(linkButtonLabel("ahead")).toBe("Linked · Ahead");
    expect(linkButtonLabel("behind")).toBe("Linked · Behind");
    expect(linkButtonLabel("diverged")).toBe("Linked · Diverged");
    expect(linkCountsText({ ...base, versions_ahead: 0, versions_behind: 0, threads_ahead: 2, threads_behind: 0 }, 3))
      .toBe("Versions: in sync (v3) · Threads: 2 ahead");
    expect(linkCountsText({ ...base, versions_ahead: 1, versions_behind: 2, threads_ahead: 1, threads_behind: 3 }, 4))
      .toBe("Versions: 1 ahead, 2 behind · Threads: 1 ahead, 3 behind");
    expect(notSentLabel(1, 2)).toBe("1 comment and 2 questions");
  });
});
