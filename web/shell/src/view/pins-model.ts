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
 * will have once measured, a pin; what the Pins switch says it
 * hides while it is off. */
export function attachedThreads(threads: Thread[], resolved: Record<string, AnchorResult>, file: string | null): Thread[] {
  return threads.filter(t => t.status === "open" && t.anchor.file === file && !(resolved[t.id] && !resolved[t.id].found));
}

/** A pin's colour: `person` (the people colour) only while its thread waits
 * on a person (unsent, answered by an agent, its delivery stalled on a
 * person, or an agent's own thread that asks something); `agent` (neutral)
 * while an agent has it, a version addressed it, or an agent's own thread
 * asks nothing; `done` (grey) once resolved. A thread's number chip beside a state
 * pill is neutral whatever this says: the pill alone asks. */
export type PinTone = "person" | "agent" | "done";
export function pinTone(s: ThreadState): PinTone {
  switch (s.kind) {
    case "unsent": case "answered": case "stalled": case "asked": return "person";
    case "with-agent": case "addressed": case "noted": return "agent";
    case "resolved": return "done";
  }
}

/** The pin card's width, and the room it keeps from the stage's edges and from its pin. */
export const CARD_W = 340;
export const CARD_GAP = 8;
/** Below this stage width the card spans the stage, less its gaps, under its pin. */
export const CARD_NARROW = 520;

export type CardPlace = { left: number; top: number; width: number; maxHeight: number };
/** The card's height assumed until it is measured. */
export const CARD_MIN_H = 240;
/** The card's tallest, where the stage has room. */
export const CARD_MAX_H = 460;
/** Below this much room on either side of its pin, a card under the pins
 * of a narrow stage may cover its pin rather than shrink further. */
const CARD_LEAST_H = 120;

/** Where a pin's card goes in a stage `stage` wide and `height` tall (0
 * while unmeasured), its content `cardH` tall (0 while unmeasured:
 * `CARD_MIN_H` is assumed), so that the whole card is always inside the
 * stage, its height capped to the room there (`maxHeight`; its messages
 * scroll within it).
 *
 * Beside the pin (`pin`, its top left; pins are 22 px): to its right where
 * it fits, else to its left, else against the stage's left edge. Its top is
 * level with the pin's where the card fits below that; else, flipped, its
 * bottom is level with the pin's where it fits above that; else it sits as
 * low as it fits, as tall as the stage allows.
 *
 * In a stage narrower than `CARD_NARROW` it spans the stage, under the pin
 * where it fits there, else over the pin where there is more room above,
 * capped to the larger room; with less than `CARD_LEAST_H` on either side it
 * sits as low as it fits, over the pin. */
export function cardPlace(pin: { left: number; top: number }, stage: number, height: number, cardH = 0): CardPlace {
  const cap = height > 0 ? Math.max(0, Math.min(CARD_MAX_H, height - 2 * CARD_GAP)) : CARD_MAX_H;
  const h = Math.min(cardH > 0 ? cardH : CARD_MIN_H, cap);
  const bottom = height - CARD_GAP;
  /** The card at `top`, as tall as it may be from there. */
  const at = (left: number, width: number, top: number, room = bottom - top): CardPlace =>
    ({ left, top, width, maxHeight: height > 0 ? Math.max(0, Math.min(CARD_MAX_H, room)) : CARD_MAX_H });
  const low = (left: number, width: number) => at(left, width, Math.max(CARD_GAP, bottom - h));
  if (stage > 0 && stage < CARD_NARROW) {
    const width = stage - 2 * CARD_GAP;
    const under = pin.top + 26;
    if (height <= 0) return at(CARD_GAP, width, under);
    const below = bottom - under, above = pin.top - 4 - CARD_GAP;
    if (h <= below) return at(CARD_GAP, width, under);
    if (Math.max(below, above) < Math.min(h, CARD_LEAST_H)) return low(CARD_GAP, width);
    if (above > below) { const tall = Math.min(h, above); return at(CARD_GAP, width, pin.top - 4 - tall, above); }
    return at(CARD_GAP, width, under);
  }
  const right = pin.left + 22 + CARD_GAP;
  const left = stage <= 0 || right + CARD_W + CARD_GAP <= stage ? right
    : pin.left - CARD_GAP - CARD_W >= CARD_GAP ? pin.left - CARD_GAP - CARD_W
    : CARD_GAP;
  const level = Math.max(CARD_GAP, pin.top - 4);
  if (height <= 0 || level + h <= bottom) return at(left, CARD_W, level);
  const flipped = pin.top + 26 - h;
  if (flipped >= CARD_GAP) return at(left, CARD_W, flipped);
  return low(left, CARD_W);
}

/** The narrowest the pin card's anchor label is shown, cut short: narrower,
 * it would be little more than an ellipsis. */
export const ANCHOR_MIN = 48;
/** How the pin card's head fits its width: `full`, the anchor label and the
 * worded buttons ("✓ Resolve", "Activity →"); `bare`, the worded buttons
 * without the label (it gives way first: the card's pin already points at
 * what it is anchored to); `compact`, the buttons as icons (✓, →), only
 * where even the words alone do not fit. `room` is the head's width; `rest`,
 * what its parts other than the anchor label take with the buttons worded,
 * the gaps between them included; `slot`, what the label's place takes
 * beside its text, empty or not (its gap and margins); `label`, its text's
 * whole width, which shows whenever it fits, however narrow. */
export type HeadFit = "full" | "bare" | "compact";
export function headFit(room: number, rest: number, slot = 0, label = Infinity): HeadFit {
  const left = room - rest - slot;
  if (room <= 0 || left >= Math.min(ANCHOR_MIN, label)) return "full";
  return left >= 0 ? "bare" : "compact";
}

/** The Pins switch, as the more menu and the Activity drawer show it:
 * whether the page's pins show, how many pins the page has (shown or not),
 * and what shows or hides them. */
export type PinsSwitch = { on: boolean; count: number; toggle(): void };
/** The switch for a page with `count` pins, or null where it has nothing
 * to switch: no pin, and the pins on. Off, it is always offered, to turn
 * them back on. */
export function pinsSwitch(on: boolean, count: number, toggle: () => void): PinsSwitch | null {
  return on && !count ? null : { on, count, toggle };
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
