import type { Anchor, Box } from "../../../bridge/src/protocol";
import { areaLabel, respaced } from "../threads";
import type { ComposerPlacement } from "./composer-place";

export { respaced };

/** A pick being commented on; `pickId` keys the composer so each pick starts
 * empty. `label` is a page's words for the spot, shown in place of the quote. */
/** `capturing`: its screenshot is still being taken, and arrives under
 * `clipToken` (`attachClip`). */
/** `shown`: the picked element's text spaced between elements (the bridge's
 * `PickDesc.text`), shown in place of its run-together quote. */
/** `byPage`: the page opened (or moved) this composer through the `comments`
 * capability, not the viewer's own pick, so its Post takes only a pointer's
 * click (`guardedAction`). */
export type Draft = {
  pickId: string;
  anchor: Anchor;
  version: number;
  clip: Blob | null;
  clipError?: string;
  label?: string;
  capturing?: boolean;
  clipToken?: string;
  byPage?: boolean;
  shown?: string;
  initialBody?: string;
  placement?: ComposerPlacement;
  targetRect?: Box | null;
};

/** How long a composer waits for a screenshot still being taken before it
 * says none was taken (the bridge's clip limit plus a margin; settable for tests). */
export const captureWait = { ms: 10_000 };
/** What a composer says when its screenshot never arrived. */
export const CAPTURE_LATE = "it was not taken in time";

/** Largest clip the daemon keeps, in bytes (its `MAX_CLIP_BYTES`). */
export const MAX_CLIP_BYTES = 5 * 1024 * 1024;

/** The composer after a page asks to open one for `d`: a fresh draft; null
 * (refused) when the open one holds typed text, unless `opts.area`, which
 * moves that composer, text kept (same `pickId`), to the new anchor. */
export function nextDraft(open: Draft | null, typed: string, d: Omit<Draft, "pickId">, opts?: { area?: boolean }, newId = () => `page-${Date.now()}-${Math.random().toString(36).slice(2)}`): Draft | null {
  if (open && typed.trim()) return opts?.area ? { ...d, pickId: open.pickId } : null;
  return { pickId: newId(), ...d };
}

/** The draft with the clip taken for `token`, when it is still the one
 * waiting for it; else the draft unchanged. */
export function withClip(dr: Draft | null, token: string, clip: Blob | null, clipError?: string): Draft | null {
  return dr && dr.clipToken === token ? { ...dr, clip, clipError, capturing: false, clipToken: undefined } : dr;
}

/** What the composer shows for its target: the page's label, else the quote
 * (its anchor's `label`, else its `shown` text, when it has one; whitespace collapsed, cut at 160 characters), else the custom anchor's
 * name, an area's label, or the element's selector. */
export function composerQuote(draft: Draft): string {
  const q = draft.anchor.quote;
  const quote = (respaced(q, draft.anchor.label) ?? respaced(q, draft.shown) ?? q)?.replace(/\s+/g, " ").trim();
  if (draft.label !== undefined) return draft.label;
  if (quote) return `«${quote.length > 160 ? `${quote.slice(0, 160)}…` : quote}»`;
  if (draft.anchor.kind === "custom") return draft.anchor.custom_name ?? "";
  if (draft.anchor.kind === "area") return areaLabel(draft.anchor);
  return draft.anchor.selector ?? "";
}

/** Whether `e` is the shortcut that posts a comment: Enter with Cmd or Ctrl
 * (either, on every platform), and not while an IME composition is in progress. */
export function isSubmitKey(e: Pick<KeyboardEvent, "key" | "metaKey" | "ctrlKey" | "isComposing">): boolean {
  return e.key === "Enter" && (e.metaKey || e.ctrlKey) && !e.isComposing;
}

/** The submit shortcut as `platform` names it: "⌘↵" on Apple platforms, "Ctrl+Enter" elsewhere. */
export function submitKeysLabel(platform = typeof navigator === "undefined" ? "" : navigator.platform): string {
  return /Mac|iPhone|iPad|iPod/.test(platform) ? "⌘↵" : "Ctrl+Enter";
}

/** The room the composer keeps from the stage's edges and from its pick. */
export const COMPOSER_GAP = 16;
/** The composer's height assumed until it is measured. */
export const COMPOSER_MIN_H = 220;
/** A region of the stage, in its pixels: from `left` to `right`, `height` tall. */
export type StageRoom = { left: number; right: number; height: number };
/** A rectangle in the stage's pixels (the frame's viewport). */
export type PickBox = { x: number; y: number; w: number; h: number };

/** Where a composer `w` wide and `h` tall (0 while unmeasured:
 * `COMPOSER_MIN_H`) goes for a pick at `pick`, inside `room`, so it covers
 * none of the pick where it can: under it, else over it, else to its right,
 * else to its left, its edge `COMPOSER_GAP` from the pick's and lined up with
 * the pick's left (or top) where the room allows; where none fits, the
 * room's bottom right corner (where a composer with no pick goes). Then
 * `moved` (the viewer's drag, in pixels) is added, and the whole composer
 * kept inside the room. */
export function composerPlace(pick: PickBox, room: StageRoom, w: number, h = 0, moved = { x: 0, y: 0 }): { left: number; top: number } {
  const g = COMPOSER_GAP;
  const ht = h > 0 ? h : COMPOSER_MIN_H;
  const minL = room.left + g, maxL = room.right - g - w, maxT = room.height - g - ht;
  const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));
  const along = clamp(pick.x, minL, Math.max(minL, maxL));
  const down = clamp(pick.y, g, Math.max(g, maxT));
  const tries: [number, number][] = [
    [along, pick.y + pick.h + g],
    [along, pick.y - g - ht],
    [pick.x + pick.w + g, down],
    [pick.x - g - w, down],
  ];
  const fits = ([l, t]: [number, number]) => l >= minL && l <= maxL && t >= g && t <= maxT;
  const [l, t] = tries.find(fits) ?? [maxL, maxT];
  return { left: clamp(l + moved.x, minL, Math.max(minL, maxL)), top: clamp(t + moved.y, g, Math.max(g, maxT)) };
}
