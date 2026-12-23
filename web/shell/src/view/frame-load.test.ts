import { describe, expect, it } from "vitest";
import { FrameLoad } from "./frame-load";

/** A `FrameLoad` whose page is the one with value `a`. */
function shown(): FrameLoad {
  const f = new FrameLoad();
  expect(f.ask("a")).toBe("a");
  expect(f.answered("a", true)).toBe(true);
  return f;
}

describe("FrameLoad", () => {
  it("counts a value once it is confirmed, not before", () => {
    const f = new FrameLoad();
    expect(f.is(undefined)).toBe(false);
    expect(f.is(null)).toBe(false);
    expect(f.ask("a")).toBe("a");
    expect(f.waiting).toBe(true);
    expect(f.is("a")).toBe(false);
    expect(f.answered("a", true)).toBe(true);
    expect(f.waiting).toBe(false);
    expect(f.is("a")).toBe(true);
    expect(f.is("b")).toBe(false);
    expect(f.is(undefined)).toBe(false);
  });
  it("asks nothing about a value no page can have", () => {
    for (const v of [undefined, null, "", 7, {}, "a b", "é", "x".repeat(257)]) {
      expect(new FrameLoad().ask(v), String(v)).toBeNull();
    }
  });
  it("counts no value that was not confirmed", () => {
    const f = new FrameLoad();
    f.ask("a");
    expect(f.answered("a", false)).toBe(false);
    expect(f.is("a")).toBe(false);
  });
  it("forgets a value at the next hello, and takes each value once", () => {
    const f = shown();
    expect(f.ask("b")).toBe("b");
    expect(f.is("a")).toBe(false);
    expect(f.answered("b", false)).toBe(false);
    expect(f.ask("a")).toBeNull();
    // Nor after a hello with no value at all.
    const g = shown();
    expect(g.ask(undefined)).toBeNull();
    expect(g.is("a")).toBe(false);
    expect(g.ask("a")).toBeNull();
  });
  it("opens nothing for a document that left, or was followed by another, before the answer", () => {
    const f = new FrameLoad();
    f.ask("a");
    f.leave();
    expect(f.answered("a", true)).toBe(false);
    expect(f.ask("a")).toBeNull();
    f.ask("b");
    f.ask("c");
    expect(f.answered("b", true)).toBe(false);
    expect(f.answered("c", true)).toBe(true);
  });
  it("lets a document asked about greet again, after a load or not", () => {
    const f = new FrameLoad();
    f.ask("a");
    f.drop();
    expect(f.answered("a", true)).toBe(false);
    expect(f.ask("a")).toBe("a");
    expect(f.ask("a")).toBe("a");
    expect(f.answered("a", true)).toBe(true);
    // The first request's answer comes late and changes nothing.
    expect(f.answered("a", true)).toBe(false);
    expect(f.is("a")).toBe(true);
  });
  it("tells an earlier document's value from the page's", () => {
    const f = shown();
    expect(f.past("a")).toBe(false);
    f.ask("b");
    expect(f.past("a")).toBe(true);
    expect(f.past("b")).toBe(false);
    expect(f.past(undefined)).toBe(false);
  });
});
