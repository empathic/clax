// Pure geometry and collision engine for shell-owned composer placement.
import type { Box } from "../../../bridge/src/protocol";

export type { Box };
export type ComposerPlacement = "near" | "side" | "corner";
export const COMPOSER_PLACEMENTS = ["near", "side", "corner"] as const;

export function isComposerPlacement(v: unknown): v is ComposerPlacement {
  return v === "near" || v === "side" || v === "corner";
}

export type PlacedComposer =
  | { mode: "corner" }
  | { mode: "anchored"; left: number; top: number; side: "right" | "left" | "below" | "above" | "side" | "clamped" };

export type PlaceInput = {
  target: Box | null;
  stage: { w: number; h: number };
  composer: { w: number; h: number };
  placement: ComposerPlacement;
  clearLeft: number;
  clearRight: number;
  narrow: boolean;
};

const MARGIN = 16;
const GAP = 12;

const clamp = (v: number, lo: number, hi: number): number => (hi <= lo ? lo : Math.max(lo, Math.min(hi, v)));

export function placeComposer(input: PlaceInput): PlacedComposer {
  const { target, stage, composer, placement, clearLeft, clearRight, narrow } = input;
  if (placement === "corner" || narrow || stage.w <= 0 || stage.h <= 0) return { mode: "corner" };
  const minX = MARGIN + Math.max(0, clearLeft);
  const maxX = stage.w - MARGIN - Math.max(0, clearRight);
  const minY = MARGIN;
  const maxY = stage.h - MARGIN;
  if (maxX - minX < composer.w) return { mode: "corner" };

  const onStage = !!target && target.x + target.w >= 0 && target.x <= stage.w && target.y + target.h >= 0 && target.y <= stage.h;

  if (placement === "side") {
    const left = clamp(maxX - composer.w, minX, maxX - composer.w);
    const ty0 = onStage ? Math.max(0, Math.min(stage.h, target!.y)) : maxY - composer.h;
    const top = clamp(ty0, minY, maxY - composer.h);
    return { mode: "anchored", side: "side", left: Math.round(left), top: Math.round(top) };
  }

  if (!onStage) return { mode: "corner" };

  const tx0 = Math.max(0, Math.min(stage.w, target!.x));
  const ty0 = Math.max(0, Math.min(stage.h, target!.y));
  const tx1 = Math.max(0, Math.min(stage.w, target!.x + target!.w));
  const ty1 = Math.max(0, Math.min(stage.h, target!.y + target!.h));

  const rLeft = tx1 + GAP;
  if (rLeft >= minX && rLeft + composer.w <= maxX) {
    return { mode: "anchored", side: "right", left: Math.round(rLeft), top: Math.round(clamp(ty0, minY, maxY - composer.h)) };
  }
  const lLeft = tx0 - GAP - composer.w;
  if (lLeft >= minX && lLeft + composer.w <= maxX) {
    return { mode: "anchored", side: "left", left: Math.round(lLeft), top: Math.round(clamp(ty0, minY, maxY - composer.h)) };
  }
  const bTop = ty1 + GAP;
  if (bTop >= minY && bTop + composer.h <= maxY) {
    return { mode: "anchored", side: "below", left: Math.round(clamp(tx0, minX, maxX - composer.w)), top: Math.round(bTop) };
  }
  const aTop = ty0 - GAP - composer.h;
  if (aTop >= minY && aTop + composer.h <= maxY) {
    return { mode: "anchored", side: "above", left: Math.round(clamp(tx0, minX, maxX - composer.w)), top: Math.round(aTop) };
  }
  return {
    mode: "anchored",
    side: "clamped",
    left: Math.round(clamp(tx1 - composer.w, minX, maxX - composer.w)),
    top: Math.round(clamp(ty1 - composer.h, minY, maxY - composer.h)),
  };
}
