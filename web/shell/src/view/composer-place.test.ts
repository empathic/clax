import { describe, expect, it } from "vitest";
import { type PlaceInput, isComposerPlacement, placeComposer } from "./composer-place";

const base = (over: Partial<PlaceInput> = {}): PlaceInput => ({
  target: { x: 100, y: 120, w: 160, h: 40 },
  stage: { w: 1000, h: 800 },
  composer: { w: 300, h: 200 },
  placement: "near",
  clearLeft: 0,
  clearRight: 0,
  narrow: false,
  ...over,
});

describe("composer-place", () => {
  it("validates ComposerPlacement hints", () => {
    expect(isComposerPlacement("near")).toBe(true);
    expect(isComposerPlacement("side")).toBe(true);
    expect(isComposerPlacement("corner")).toBe(true);
    for (const bad of ["top", "left", "", null, undefined, 42]) {
      expect(isComposerPlacement(bad)).toBe(false);
    }
  });

  it("places near right when space allows, then flips left, below, above, and clamped", () => {
    // Right of a left-side target.
    expect(placeComposer(base({ target: { x: 100, y: 120, w: 160, h: 40 } }))).toEqual({
      mode: "anchored",
      side: "right",
      left: 272,
      top: 120,
    });

    // Target near right edge: flips left.
    expect(placeComposer(base({ target: { x: 760, y: 120, w: 180, h: 40 } }))).toEqual({
      mode: "anchored",
      side: "left",
      left: 448,
      top: 120,
    });

    // Wide target near top blocking left and right: flips below.
    expect(placeComposer(base({ target: { x: 120, y: 80, w: 760, h: 60 } }))).toEqual({
      mode: "anchored",
      side: "below",
      left: 120,
      top: 152,
    });

    // Wide target near bottom blocking left, right, and below: flips above.
    expect(placeComposer(base({ target: { x: 120, y: 680, w: 760, h: 60 } }))).toEqual({
      mode: "anchored",
      side: "above",
      left: 120,
      top: 468,
    });

    // Huge full-stage target: clamps cleanly inside stage bounds.
    const clamped = placeComposer(base({ target: { x: 20, y: 20, w: 960, h: 760 } }));
    expect(clamped).toEqual({ mode: "anchored", side: "clamped", left: 680, top: 580 });
  });

  it("handles partially clipped, off-stage, and zero-size DocPoint targets", () => {
    // Partially clipped on the left edge: still anchored inside stage.
    const partial = placeComposer(base({ target: { x: -40, y: 100, w: 180, h: 50 } }));
    expect(partial).toEqual({ mode: "anchored", side: "right", left: 152, top: 100 });

    // Off-stage in any direction: falls back to corner.
    for (const off of [
      null,
      { x: -200, y: 100, w: 100, h: 40 },
      { x: 1050, y: 100, w: 100, h: 40 },
      { x: 100, y: -100, w: 100, h: 40 },
      { x: 100, y: 900, w: 100, h: 40 },
    ]) {
      expect(placeComposer(base({ target: off }))).toEqual({ mode: "corner" });
    }

    // Zero-size DocPoint (from customAnchors().compose(anchor, {x, y})) anchors beside the point.
    expect(placeComposer(base({ target: { x: 200, y: 240, w: 0, h: 0 } }))).toEqual({
      mode: "anchored",
      side: "right",
      left: 212,
      top: 240,
    });
  });

  it("supports side and corner hints, narrow viewports, and floating drawer clearance", () => {
    expect(placeComposer(base({ placement: "corner" }))).toEqual({ mode: "corner" });
    expect(placeComposer(base({ narrow: true }))).toEqual({ mode: "corner" });
    expect(placeComposer(base({ stage: { w: 320, h: 600 } }))).toEqual({ mode: "corner" });

    // Side pins to the stage right edge aligned vertically with the target.
    expect(placeComposer(base({ placement: "side", target: { x: 80, y: 260, w: 120, h: 40 } }))).toEqual({
      mode: "anchored",
      side: "side",
      left: 684,
      top: 260,
    });

    // Side with floating drawer on the right shifts left to clear the drawer.
    expect(placeComposer(base({ placement: "side", clearRight: 360, target: { x: 80, y: 260, w: 120, h: 40 } }))).toEqual({
      mode: "anchored",
      side: "side",
      left: 324,
      top: 260,
    });

    // Near flips left when right floating drawer clearance blocks the right side.
    expect(placeComposer(base({ target: { x: 400, y: 200, w: 120, h: 40 }, clearRight: 360 }))).toEqual({
      mode: "anchored",
      side: "left",
      left: 88,
      top: 200,
    });

    // Floating drawer on the left keeps left-side placement clear of clearLeft.
    const leftClear = placeComposer(base({ target: { x: 760, y: 200, w: 180, h: 40 }, clearLeft: 340 }));
    expect(leftClear).toEqual({ mode: "anchored", side: "left", left: 448, top: 200 });
    expect(leftClear.mode === "anchored" && leftClear.left).toBeGreaterThanOrEqual(340 + 16);
  });
});
