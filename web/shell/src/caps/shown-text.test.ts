import { describe, expect, it } from "vitest";
import { shownText } from "./shown-text";

describe("shownText", () => {
  it("shows a character that reorders or hides text by its code point, and leaves the rest", () => {
    expect(shownText("a‮b​c﻿")).toBe("a⟨U+202E⟩b⟨U+200B⟩c⟨U+FEFF⟩");
    expect(shownText("plain – text\n")).toBe("plain – text\n");
  });
});
