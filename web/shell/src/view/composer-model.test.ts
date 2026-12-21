import { describe, expect, it } from "vitest";
import { COMPOSER_GAP as G, COMPOSER_MIN_H, type Draft, composerPlace, composerQuote, isSubmitKey, submitKeysLabel } from "./composer-model";

const d = (anchor: Record<string, unknown>, label?: string) => ({ pickId: "p", version: 1, clip: null, label, anchor: { file: "index.html", ...anchor } }) as unknown as Draft;

describe("composerQuote", () => {
  it("prefers the page's label, then the quote in guillemets cut at 160 characters, then the custom name, area label or selector", () => {
    expect(composerQuote(d({ quote: "x" }, "Chart"))).toBe("Chart");
    expect(composerQuote(d({ quote: "  a\n  b " }))).toBe("«a b»");
    expect(composerQuote({ ...d({ quote: "Mon5 km" }), shown: "Mon 5 km" })).toBe("«Mon 5 km»");
    expect(composerQuote(d({ quote: "Mon5 km", label: "Mon 5 km" }))).toBe("«Mon 5 km»");
    expect(composerQuote(d({ quote: "q".repeat(200) }))).toBe(`«${"q".repeat(160)}…»`);
    expect(composerQuote(d({ kind: "custom", custom_name: "Row 3" }))).toBe("Row 3");
    expect(composerQuote(d({ kind: "area", selector: "main", area: { x: 0, y: 0, w: 0.5, h: 0.25 } }))).toBe("Area in main (50% × 25%)");
    expect(composerQuote(d({ kind: "element", selector: "body > h2" }))).toBe("body > h2");
  });
  it("shows an empty label from the page rather than the quote", () => {
    expect(composerQuote(d({ quote: "x" }, ""))).toBe("");
  });
});

describe("isSubmitKey and submitKeysLabel", () => {
  it("is Enter with Cmd or Ctrl, outside an IME composition", () => {
    const k = { key: "Enter", metaKey: false, ctrlKey: false, isComposing: false };
    expect(isSubmitKey({ ...k, metaKey: true })).toBe(true);
    expect(isSubmitKey({ ...k, ctrlKey: true })).toBe(true);
    expect(isSubmitKey(k)).toBe(false);
    expect(isSubmitKey({ ...k, metaKey: true, isComposing: true })).toBe(false);
    expect(isSubmitKey({ ...k, key: "a", metaKey: true })).toBe(false);
    expect(submitKeysLabel("MacIntel")).toBe("⌘↵");
    expect(submitKeysLabel("Win32")).toBe("Ctrl+Enter");
    expect(submitKeysLabel("Linux x86_64")).toBe("Ctrl+Enter");
  });
});

describe("composerPlace", () => {
  const room = { left: 0, right: 1000, height: 800 };
  it("opens under the pick, lined up with its left, where it fits", () => {
    expect(composerPlace({ x: 100, y: 100, w: 300, h: 40 }, room, 360, 200)).toEqual({ left: 100, top: 140 + G });
  });
  it("goes over the pick near the stage's foot, and beside a pick too tall for either", () => {
    expect(composerPlace({ x: 100, y: 600, w: 300, h: 40 }, room, 360, 200)).toEqual({ left: 100, top: 600 - G - 200 });
    expect(composerPlace({ x: 100, y: 100, w: 300, h: 600 }, room, 360, 200)).toEqual({ left: 400 + G, top: 100 });
    expect(composerPlace({ x: 600, y: 100, w: 380, h: 600 }, room, 360, 200)).toEqual({ left: 600 - G - 360, top: 100 });
  });
  it("covering the pick only where nothing else fits, in the room's corner", () => {
    expect(composerPlace({ x: 0, y: 0, w: 1000, h: 800 }, room, 360, 200)).toEqual({ left: 1000 - G - 360, top: 800 - G - 200 });
  });
  it("assumes a height until measured, and keeps clear of a floating window's side", () => {
    expect(composerPlace({ x: 100, y: 600, w: 300, h: 40 }, room, 360)).toEqual({ left: 100, top: 600 - G - COMPOSER_MIN_H });
    expect(composerPlace({ x: 800, y: 100, w: 100, h: 40 }, { left: 0, right: 700, height: 800 }, 360, 200).left).toBe(700 - G - 360);
  });
  it("adds the viewer's move, kept inside the room", () => {
    expect(composerPlace({ x: 100, y: 100, w: 300, h: 40 }, room, 360, 200, { x: 50, y: -30 })).toEqual({ left: 150, top: 140 + G - 30 });
    expect(composerPlace({ x: 100, y: 100, w: 300, h: 40 }, room, 360, 200, { x: 5000, y: 5000 })).toEqual({ left: 1000 - G - 360, top: 800 - G - 200 });
  });
});
