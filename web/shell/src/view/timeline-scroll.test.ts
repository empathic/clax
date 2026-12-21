import { describe, expect, it } from "vitest";
import { type Place, freshLines, heldTop, stayed } from "./timeline-scroll";

describe("stayed", () => {
  it("keeps the keys that kept their order and leaves out the one that moved up", () => {
    expect(stayed(["day", "l3", "a", "l2", "b", "c", "l1"], ["day", "l4", "b", "l3", "a", "l2", "c", "l1"])).toEqual(new Set(["day", "l3", "a", "l2", "c", "l1"]));
  });

  it("leaves out keys gone, and takes in none that are new", () => {
    expect(stayed(["a", "b", "c"], ["x", "a", "c"])).toEqual(new Set(["a", "c"]));
    expect(stayed([], ["a"])).toEqual(new Set());
  });
});

describe("heldTop", () => {
  const away: Place = { top: 500, atTop: false, order: ["day", "l3", "a", "l2", "b", "c", "l1"], marks: [{ key: "b", y: 10 }, { key: "c", y: 60 }, { key: "l1", y: 120 }] };

  it("puts the first mark in view back where it was when lines arrive above it", () => {
    // A new line (l4) and its row, 80 px, above: b is 80 px lower now.
    const after = new Map([["day", -480], ["l4", -460], ["x", -420], ["l3", -400], ["a", -380], ["l2", -200], ["b", 90], ["c", 140], ["l1", 200]]);
    expect(heldTop(away, 500, after)).toBe(580);
  });

  it("skips a mark that moved up to a newer line, and holds on the next", () => {
    // b moved to the top under l4; c is now where b was, 50 px higher.
    const after = new Map([["day", -480], ["l4", -460], ["b", -440], ["l3", -400], ["a", -380], ["l2", -200], ["c", 10], ["l1", 70]]);
    expect(heldTop(away, 500, after)).toBe(450);
  });

  it("keeps the row focus is in where it was on screen, though a post moved it up to a newer line", () => {
    // b, whose card is being typed in, moved to the top under l4: the scroller follows it there.
    const after = new Map([["day", -480], ["l4", -460], ["b", -440], ["l3", -400], ["a", -380], ["l2", -200], ["c", 10], ["l1", 70]]);
    expect(heldTop(away, 500, after, "b")).toBe(50);
    // A focused entry that was out of view, or is gone, holds nothing.
    expect(heldTop(away, 500, after, "a")).toBe(450);
    expect(heldTop(away, 500, new Map([["c", 10]]), "b")).toBe(450);
  });

  it("undoes the browser's own adjustment: it measures from where the scroller is now", () => {
    const after = new Map([["day", -400], ["l3", -320], ["a", -300], ["l2", -120], ["b", 170], ["c", 220], ["l1", 280]]);
    // The browser already scrolled to 420; b stands 160 px lower than it was.
    expect(heldTop(away, 420, after)).toBe(580);
  });

  it("stays where it was at the top of the list, so new lines appear there", () => {
    expect(heldTop({ ...away, top: 0, atTop: true }, 37, new Map([["b", 300]]))).toBe(0);
  });

  it("stays where it was when no mark is left", () => {
    expect(heldTop(away, 300, new Map([["z", 0]]))).toBe(500);
  });

  it("never goes above the scroller's top", () => {
    expect(heldTop(away, 20, new Map([["b", -100]]))).toBe(0);
  });
});

describe("freshLines", () => {
  const L = (key: string, at: string) => ({ key, at });
  const lines = [L("v1", "09:00"), L("made:a", "09:10")];

  it("sees every line of a list just shown", () => {
    const r = freshLines(null, lines, false, new Set());
    expect(r.fresh).toEqual([]);
    expect([...r.seen]).toEqual([["v1", "09:00"], ["made:a", "09:10"]]);
  });

  it("counts lines that arrive while the viewer is away from the top, newest first", () => {
    const { seen } = freshLines(null, lines, false, new Set());
    const r = freshLines(seen, [...lines, L("answered:a.2", "10:00"), L("version:2", "10:05")], false, new Set());
    expect(r.fresh).toEqual(["version:2", "answered:a.2"]);
    expect(r.seen.has("version:2")).toBe(false);
  });

  it("counts a line whose time grew as arrived again", () => {
    const { seen } = freshLines(null, lines, false, new Set());
    const r = freshLines(seen, [L("v1", "09:00"), L("made:a", "10:30")], false, new Set());
    expect(r.fresh).toEqual(["made:a"]);
    expect(r.seen.get("made:a")).toBe("09:10");
  });

  it("sees a line once its head is in view, and every line at the top", () => {
    const { seen } = freshLines(null, lines, false, new Set());
    const more = [...lines, L("x", "10:00"), L("y", "10:05")];
    const partly = freshLines(seen, more, false, new Set(["y"]));
    expect(partly.fresh).toEqual(["x"]);
    const top = freshLines(partly.seen, more, true, new Set());
    expect(top.fresh).toEqual([]);
    expect(freshLines(top.seen, more, false, new Set()).fresh).toEqual([]);
  });

  it("forgets lines no longer listed", () => {
    const { seen } = freshLines(null, lines, false, new Set());
    expect([...freshLines(seen, [L("v1", "09:00")], false, new Set()).seen.keys()]).toEqual(["v1"]);
  });
});
