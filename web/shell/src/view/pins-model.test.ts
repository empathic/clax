import { describe, expect, it } from "vitest";
import type { AnchorResult } from "../../../bridge/src/protocol";
import type { Thread } from "../threads";
import { keepPins, pinsShown, ANCHOR_MIN, CARD_GAP, CARD_MAX_H, CARD_MIN_H, CARD_W, PIN_RIGHT_ROOM, attachedThreads, cardPlace, headFit, pinPlaces, pinsSwitch, pinTone } from "./pins-model";

const t = (id: string, file = "index.html", status: "open" | "resolved" = "open") => ({ id, status, anchor: { file } }) as unknown as Thread;
const at = (x: number, y: number, w = 100, h = 20): AnchorResult => ({ id: "x", found: true, method: "selector", rect: { x, y, w, h } }) as AnchorResult;

describe("pinPlaces", () => {
  it("numbers attached open threads on the page and skips unmeasured and scrolled-away ones without renumbering", () => {
    const threads = [t("a"), t("b"), t("c"), t("d", "other.html"), t("e", "index.html", "resolved"), t("f")];
    const places = pinPlaces(threads, { a: at(10, 50), b: { id: "b", found: true, method: "selector", rect: null } as AnchorResult, c: at(10, -40, 100, 30), f: at(10, 100) }, "index.html", 0);
    expect(places.map(p => [p.thread.id, p.n])).toEqual([["a", 1], ["f", 4]]);
    expect(places[0]).toMatchObject({ left: 98, top: 38 });
  });
  it("keeps a pin clear of the stage's right edge", () => {
    const [p] = pinPlaces([t("a")], { a: at(0, 50, 1000) }, "index.html", 800);
    expect(p.left).toBe(800 - PIN_RIGHT_ROOM);
  });
  it("draws no pins over a document that did not greet", () => {
    expect(pinPlaces([t("a")], { a: at(0, 50) }, null, 0)).toEqual([]);
  });
});

describe("attachedThreads", () => {
  it("counts the open threads on the page that are not detached, measured or not", () => {
    const threads = [t("a"), t("b"), t("c", "other.html"), t("d", "index.html", "resolved")];
    const lost = { id: "b", found: false, method: "selector", rect: null } as unknown as AnchorResult;
    expect(attachedThreads(threads, { b: lost }, "index.html").map(x => x.id)).toEqual(["a"]);
    expect(attachedThreads(threads, {}, "index.html").map(x => x.id)).toEqual(["a", "b"]);
  });
});

describe("pinTone", () => {
  it("takes the people colour only while a person is waited on, neutral with an agent, grey resolved", () => {
    expect(pinTone({ kind: "unsent" })).toBe("person");
    expect(pinTone({ kind: "answered", agent: "claude" })).toBe("person");
    expect(pinTone({ kind: "stalled", why: "withheld" })).toBe("person");
    expect(pinTone({ kind: "asked" })).toBe("person");
    expect(pinTone({ kind: "noted" })).toBe("agent");
    expect(pinTone({ kind: "with-agent", working: true })).toBe("agent");
    expect(pinTone({ kind: "with-agent", working: false })).toBe("agent");
    expect(pinTone({ kind: "addressed", v: 2 })).toBe("agent");
    expect(pinTone({ kind: "resolved" })).toBe("done");
  });
});

describe("cardPlace", () => {
  it("puts the card to the pin's right where it fits, level with it", () => {
    expect(cardPlace({ left: 100, top: 200 }, 1200, 900)).toEqual({ left: 100 + 22 + CARD_GAP, top: 196, width: CARD_W, maxHeight: CARD_MAX_H });
  });
  it("puts it to the pin's left near the stage's right edge, and against the left edge when neither side fits", () => {
    expect(cardPlace({ left: 1000, top: 200 }, 1200, 900).left).toBe(1000 - CARD_GAP - CARD_W);
    expect(cardPlace({ left: 300, top: 200 }, 640, 900).left).toBe(CARD_GAP);
  });
  /** The card, wholly inside a stage `height` tall. */
  const inside = (c: { top: number; maxHeight: number }, height: number, cardH: number) =>
    c.top >= CARD_GAP && c.top + Math.min(cardH, c.maxHeight) <= height - CARD_GAP;
  it("flips above its pin near the stage's foot, its bottom level with the pin's", () => {
    const c = cardPlace({ left: 100, top: 780 }, 1200, 840, 400);
    expect(c.top + 400).toBe(780 + 22 + 4);
    expect(inside(c, 840, 400)).toBe(true);
    // Unmeasured, it is taken as CARD_MIN_H tall.
    expect(cardPlace({ left: 100, top: 850 }, 1200, 900).top).toBe(850 + 26 - CARD_MIN_H);
  });
  it("stays level with its pin while it fits below, and grows to the room there", () => {
    const c = cardPlace({ left: 100, top: 300 }, 1200, 840, 400);
    expect(c).toMatchObject({ top: 296, maxHeight: CARD_MAX_H });
    expect(cardPlace({ left: 100, top: 300 }, 1200, 700, 300).maxHeight).toBe(700 - CARD_GAP - 296);
  });
  it("fits neither side: sits as low as it fits, capped to the stage, never above it", () => {
    const c = cardPlace({ left: 100, top: 250 }, 1200, 500, 470);
    expect(c.top).toBe(500 - CARD_GAP - CARD_MAX_H);
    expect(c.maxHeight).toBe(CARD_MAX_H);
    expect(inside(c, 500, 470)).toBe(true);
    expect(cardPlace({ left: 100, top: 100 }, 1200, 200).top).toBe(CARD_GAP);
    expect(cardPlace({ left: 100, top: 100 }, 1200, 200).maxHeight).toBe(200 - 2 * CARD_GAP);
  });
  it("is always wholly inside the stage, whatever its pin's place and its height", () => {
    for (const height of [300, 500, 840, 1200]) for (const top of [0, 40, 150, 260, 420, 700, 1100]) for (const cardH of [0, 120, 260, 460, 900]) {
      if (top > height) continue;
      for (const stage of [390, 1200]) {
        const c = cardPlace({ left: 200, top }, stage, height, cardH);
        expect(inside(c, height, cardH || CARD_MIN_H), JSON.stringify({ height, top, cardH, stage, c })).toBe(true);
      }
    }
  });
  it("spans a narrow stage under its pin, over it where there is more room above", () => {
    expect(cardPlace({ left: 300, top: 40 }, 390, 800)).toMatchObject({ left: CARD_GAP, top: 66, width: 390 - 2 * CARD_GAP });
    const c = cardPlace({ left: 300, top: 700 }, 390, 800, 400);
    expect(c.top + 400).toBe(700 - 4);
    expect(c.maxHeight).toBe(CARD_MAX_H);
  });
});

describe("headFit", () => {
  it("hides the anchor label first, and shows the buttons as icons only where their words alone do not fit", () => {
    // The label at its least beside the words, in its place (gap and margins).
    expect(headFit(320, 320 - 12 - ANCHOR_MIN, 12)).toBe("full");
    expect(headFit(320, 321 - 12 - ANCHOR_MIN, 12)).toBe("bare");
    // A short label shows whenever it fits whole.
    expect(headFit(320, 320 - 12 - 30, 12, 30)).toBe("full");
    expect(headFit(320, 321 - 12 - 30, 12, 30)).toBe("bare");
    // The words alone, exactly, beside the label's empty place.
    expect(headFit(320, 308, 12)).toBe("bare");
    expect(headFit(320, 309, 12)).toBe("compact");
    // Not measured yet: as it is drawn first.
    expect(headFit(0, 500)).toBe("full");
  });
});

describe("pinsSwitch", () => {
  it("is offered while the page has pins, and always while they are off, to turn them back on", () => {
    const toggle = () => {};
    expect(pinsSwitch(true, 2, toggle)).toEqual({ on: true, count: 2, toggle });
    expect(pinsSwitch(true, 0, toggle)).toBeNull();
    expect(pinsSwitch(false, 0, toggle)).toEqual({ on: false, count: 0, toggle });
  });
});

describe("the Pins switch", () => {
  it("is on for every clax until switched off, and is kept for the session only", () => {
    sessionStorage.clear();
    localStorage.clear();
    expect(pinsShown("a")).toBe(true);
    keepPins("a", false);
    expect(pinsShown("a")).toBe(false);
    expect(pinsShown("b")).toBe(true);
    expect(localStorage.length).toBe(0);
    keepPins("a", true);
    expect(pinsShown("a")).toBe(true);
    expect(sessionStorage.length).toBe(0);
  });
});
