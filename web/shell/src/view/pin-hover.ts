// Which pin's card is open over the frame, and whether it stays. Hovering a
// pin (or focusing it) shows its card after `PIN_OPEN_MS`; the card stays
// while the pointer is in the pin or the card, and closes `PIN_CLOSE_MS`
// after it leaves both. A click, a tap or Enter on the pin, or focus or
// typing inside the card, keeps it (`sticky`) until it is closed (its
// close control, Escape, a press outside it); a pointer's click on the pin
// of a card that stays only lets it go (`release`): it is a hover card
// again, closing once the pointer leaves. Pure: the timer is injected (`clock.ts`'s
// `after` in the shell, a fake in tests).

export const PIN_OPEN_MS = 180;
export const PIN_CLOSE_MS = 260;

export type PinOpen = { tid: string; sticky: boolean } | null;
type Timer = (ms: number, fn: () => void, label?: string) => () => void;

export class PinHover {
  open: PinOpen = null;
  private cancel: (() => void) | null = null;

  constructor(private readonly timer: Timer, private readonly changed: (open: PinOpen) => void) {}

  private set(open: PinOpen): void {
    this.open = open;
    this.changed(open);
  }

  private stop(): void {
    this.cancel?.();
    this.cancel = null;
  }

  /** The pointer came to pin `tid`, or focus did: its card shows, unless another stays. */
  enter(tid: string): void {
    if (this.open?.sticky) return;
    this.stop();
    if (this.open?.tid === tid) return;
    this.cancel = this.timer(PIN_OPEN_MS, () => { this.cancel = null; if (!this.open?.sticky) this.set({ tid, sticky: false }); }, "pin-open");
  }

  /** The pointer came into the open card: it stays while the pointer is there. */
  stay(): void { this.stop(); }

  /** The pointer left a pin or the card, or focus left them: a card that does not stay closes soon after. */
  leave(): void {
    this.stop();
    if (!this.open || this.open.sticky) return;
    this.cancel = this.timer(PIN_CLOSE_MS, () => { this.cancel = null; if (this.open && !this.open.sticky) this.set(null); }, "pin-close");
  }

  /** A click, tap or Enter on pin `tid`: its card opens and stays. */
  press(tid: string): void {
    this.stop();
    this.set({ tid, sticky: true });
  }

  /** A pointer's click on the pin of the card that stays: it no longer
   * stays, and closes once the pointer has left the pin and the card. */
  release(): void {
    this.stop();
    if (this.open?.sticky) this.set({ ...this.open, sticky: false });
  }

  /** Focus or typing inside the open card: it stays until closed. */
  keep(): void {
    this.stop();
    if (this.open && !this.open.sticky) this.set({ ...this.open, sticky: true });
  }

  /** ×, Escape, a press outside, or its pin gone: the card closes. */
  close(): void {
    this.stop();
    if (this.open) this.set(null);
  }
}
