import { describe, expect, it } from "vitest";
import { lineDiff } from "./line-diff";

const shown = (before: string, after: string, limit?: number) => lineDiff(before, after, limit).map(l => `${l.kind === "same" ? " " : l.kind === "add" ? "+" : "-"}${l.text}`);

describe("lineDiff", () => {
  it("keeps the common lines and marks what was removed and added", () => {
    expect(shown("a\nb\nc\nd", "a\nB\nc\nd\ne")).toEqual([" a", "-b", "+B", " c", " d", "+e"]);
  });

  it("matches lines moved within the middle by their longest common run", () => {
    expect(shown("x\n1\n2\n3\ny", "x\n2\n3\n4\ny")).toEqual([" x", "-1", " 2", " 3", "+4", " y"]);
  });

  it("an empty side is all added or all removed", () => {
    expect(shown("", "a\nb")).toEqual(["+a", "+b"]);
    expect(shown("a\nb", "")).toEqual(["-a", "-b"]);
    expect(shown("same", "same")).toEqual([" same"]);
  });

  it("a middle too large to match shows every line of both texts, never fewer", () => {
    expect(shown("h\n1\n2\nt", "h\n3\n1\nt", 4)).toEqual([" h", "-1", "-2", "+3", "+1", " t"]);
  });

  it("reads a final newline as ending the last line", () => {
    expect(shown("a\nb\n", "a\nc\n")).toEqual([" a", "-b", "+c"]);
  });

  it("reads CRLF line ends as LF", () => {
    expect(shown("a\r\nb", "a\nb")).toEqual([" a", " b"]);
  });
});
