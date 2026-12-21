import { describe, expect, it } from "vitest";
import { PIN_CLOSE_MS, PIN_OPEN_MS, PinHover, type PinOpen } from "./pin-hover";

/** A PinHover on a fake timer: `tick(ms)` runs what falls due. */
function rig() {
  let now = 0;
  const due: { at: number; fn: () => void; live: boolean }[] = [];
  const seen: PinOpen[] = [];
  const h = new PinHover((ms, fn) => { const e = { at: now + ms, fn, live: true }; due.push(e); return () => { e.live = false; }; }, o => seen.push(o));
  const tick = (ms: number) => {
    now += ms;
    for (const e of [...due]) if (e.live && e.at <= now) { e.live = false; e.fn(); }
  };
  return { h, tick, seen };
}

describe("PinHover", () => {
  it("shows a hovered pin's card after a moment, and closes it shortly after the pointer leaves", () => {
    const { h, tick } = rig();
    h.enter("a");
    tick(PIN_OPEN_MS - 1);
    expect(h.open).toBeNull();
    tick(1);
    expect(h.open).toEqual({ tid: "a", sticky: false });
    h.leave();
    tick(PIN_CLOSE_MS - 1);
    expect(h.open).not.toBeNull();
    tick(1);
    expect(h.open).toBeNull();
  });
  it("keeps the card while the pointer moves from the pin into the card", () => {
    const { h, tick } = rig();
    h.enter("a");
    tick(PIN_OPEN_MS);
    h.leave();
    tick(PIN_CLOSE_MS - 10);
    h.stay();
    tick(PIN_CLOSE_MS * 4);
    expect(h.open).toEqual({ tid: "a", sticky: false });
  });
  it("never opens a pin the pointer only passed over", () => {
    const { h, tick, seen } = rig();
    h.enter("a");
    tick(PIN_OPEN_MS / 2);
    h.leave();
    tick(PIN_OPEN_MS * 4);
    expect(seen).toEqual([]);
  });
  it("keeps a pressed pin's card until it is closed, whatever the pointer does", () => {
    const { h, tick } = rig();
    h.press("a");
    expect(h.open).toEqual({ tid: "a", sticky: true });
    h.leave();
    h.enter("b");
    tick(PIN_OPEN_MS + PIN_CLOSE_MS);
    expect(h.open).toEqual({ tid: "a", sticky: true });
    h.press("b");
    expect(h.open).toEqual({ tid: "b", sticky: true });
    h.close();
    expect(h.open).toBeNull();
  });
  it("makes a hovered card stay once focus or typing goes into it", () => {
    const { h, tick } = rig();
    h.enter("a");
    tick(PIN_OPEN_MS);
    h.keep();
    h.leave();
    tick(PIN_CLOSE_MS * 2);
    expect(h.open).toEqual({ tid: "a", sticky: true });
  });
  it("moves a card that does not stay to the next pin hovered", () => {
    const { h, tick } = rig();
    h.enter("a");
    tick(PIN_OPEN_MS);
    h.leave();
    h.enter("b");
    tick(PIN_OPEN_MS);
    expect(h.open).toEqual({ tid: "b", sticky: false });
  });
});
