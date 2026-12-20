import type { AnchorResult } from "../../../bridge/src/protocol";
import type { Thread } from "../threads";
import type { ThreadState } from "./timeline-model";

/** Room a pin keeps from the stage's right edge: its own 22 px plus 16 px for a
 * classic scrollbar in the frame. */
export const PIN_RIGHT_ROOM = 38;

export type PinPlace = { thread: Thread; n: number; left: number; top: number };

/** Where each pin goes over the frame: the open threads on `file` (none when
 * it is null, a document that did not greet) that are not detached, numbered
 * like the sidebar's Open section; only those found with a rectangle not
 * wholly above the frame get a pin, at the rectangle's top right, never past
 * `stage` (its width; 0 while unmeasured) minus the scrollbar's room. */
export function pinPlaces(threads: Thread[], resolved: Record<string, AnchorResult>, file: string | null, stage: number): PinPlace[] {
  const out: PinPlace[] = [];
  attachedThreads(threads, resolved, file).forEach((t, i) => {
    const r = resolved[t.id]?.rect;
    if (!r || r.y + r.h <= 0) return;
    let left = r.x + r.w - 12;
    if (stage > 0) left = Math.min(left, stage - PIN_RIGHT_ROOM);
    out.push({ thread: t, n: i + 1, left: Math.max(0, left), top: Math.max(0, r.y - 12) });
  });
  return out;
}

/** The open threads on `file` that are not detached: the ones that have, or
 * will have once measured, a pin; what the top bar's Pins switch says it
 * hides while it is off. */
export function attachedThreads(threads: Thread[], resolved: Record<string, AnchorResult>, file: string | null): Thread[] {
  return threads.filter(t => t.status === "open" && t.anchor.file === file && !(resolved[t.id] && !resolved[t.id].found));
}

/** A pin's colour: `person` (the people colour) only while its thread waits
 * on a person (unsent, answered by an agent, or its delivery stalled on a
 * person); `agent` (neutral) while an agent has it or a version addressed
 * it; `done` (grey) once resolved. A thread's number chip beside a state
 * pill is neutral whatever this says: the pill alone asks. */
export type PinTone = "person" | "agent" | "done";
export function pinTone(s: ThreadState): PinTone {
  switch (s.kind) {
    case "unsent": case "answered": case "stalled": return "person";
    case "with-agent": case "addressed": return "agent";
    case "resolved": return "done";
  }
}

/** The pin card's width, and the room it keeps from the stage's edges and from its pin. */
export const CARD_W = 340;
export const CARD_GAP = 8;
/** Below this stage width the card spans the stage, less its gaps, under its pin. */
export const CARD_NARROW = 520;

export type CardPlace = { left: number; top: number; width: number; maxHeight: number };
/** At least this much of the card shows below its top, where the stage is tall enough. */
export const CARD_MIN_H = 240;
/** The card's tallest, where the stage has room. */
export const CARD_MAX_H = 460;

/** Where a pin's card goes in a stage `stage` wide and `height` tall (0
 * while unmeasured): beside the pin (`pin`, its top left; pins are 22 px),
 * to its right where it fits, else to its left, else against the stage's
 * left edge; its top level with the pin's, moved up so at least
 * `CARD_MIN_H` of it shows, never above the stage. In a stage narrower
 * than `CARD_NARROW` it spans the stage, under the pin. */
export function cardPlace(pin: { left: number; top: number }, stage: number, height: number): CardPlace {
  const fit = (top: number) => (height > 0 ? Math.max(CARD_GAP, Math.min(top, height - CARD_MIN_H - CARD_GAP)) : Math.max(CARD_GAP, top));
  const room = (top: number) => (height > 0 ? Math.min(CARD_MAX_H, Math.max(120, height - top - CARD_GAP)) : CARD_MAX_H);
  if (stage > 0 && stage < CARD_NARROW) {
    const top = fit(pin.top + 26);
    return { left: CARD_GAP, top, width: stage - 2 * CARD_GAP, maxHeight: room(top) };
  }
  const right = pin.left + 22 + CARD_GAP;
  const left = stage <= 0 || right + CARD_W + CARD_GAP <= stage ? right
    : pin.left - CARD_GAP - CARD_W >= CARD_GAP ? pin.left - CARD_GAP - CARD_W
    : CARD_GAP;
  const top = fit(pin.top - 4);
  return { left, top, width: CARD_W, maxHeight: room(top) };
}

/** Where this tab keeps a clax's Pins switch: sessionStorage, so the switch
 * lasts this tab's session and every clax starts with its pins on. */
export const pinsKey = (id: string): string => `clax.pins.${id}`;
/** Whether clax `id`'s pins show in this tab: on unless switched off this session. */
export function pinsShown(id: string): boolean {
  try { return sessionStorage.getItem(pinsKey(id)) !== "off"; } catch { return true; }
}
/** Keeps clax `id`'s Pins switch for this tab's session. */
export function keepPins(id: string, on: boolean): void {
  try { if (on) sessionStorage.removeItem(pinsKey(id)); else sessionStorage.setItem(pinsKey(id), "off"); } catch { /* storage unavailable: this load keeps it */ }
}
