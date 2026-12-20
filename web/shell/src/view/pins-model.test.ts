import { describe, expect, it } from "vitest";
import type { AnchorResult } from "../../../bridge/src/protocol";
import type { Thread } from "../threads";
import { keepPins, pinsShown, CARD_GAP, CARD_MAX_H, CARD_MIN_H, CARD_W, PIN_RIGHT_ROOM, attachedThreads, cardPlace, pinPlaces, pinTone } from "./pins-model";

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
  it("moves up near the stage's foot so enough of it shows, never above the stage", () => {
    expect(cardPlace({ left: 100, top: 850 }, 1200, 900).top).toBe(900 - CARD_MIN_H - CARD_GAP);
    expect(cardPlace({ left: 100, top: 100 }, 1200, 200).top).toBe(CARD_GAP);
  });
  it("spans a narrow stage under its pin", () => {
    expect(cardPlace({ left: 300, top: 40 }, 390, 800)).toMatchObject({ left: CARD_GAP, top: 66, width: 390 - 2 * CARD_GAP });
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
