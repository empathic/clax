/** The confirmed load of a frame on a path (`isPathFrame`). The daemon gives
 * each load of a page a value on its bridge tag, the bridge says it with
 * every message (`load`), and a frame's messages count only with the value
 * confirmed for this load (`POST /api/artifacts/<id>/frame-load`).
 *
 * A value stands for one document, and is taken once. */
export class FrameLoad {
  /** The value of the page shown, once the daemon knew it. */
  private accepted: string | null = null;
  /** The value of the hello being asked about. */
  private asking: string | null = null;
  private readonly spent = new Set<string>();

  /** Whether a message that says `load` is from the page shown. */
  is(load: unknown): boolean {
    return typeof load === "string" && load === this.accepted;
  }

  /** Whether a hello waits for the daemon's answer. */
  get waiting(): boolean {
    return this.asking !== null;
  }

  /** Whether the daemon is asked about `load`. */
  asks(load: string): boolean {
    return load === this.asking;
  }

  /** Whether `load` is a value of neither the page shown nor the document
   * asked about: a document's that was there before. */
  past(load: unknown): boolean {
    return typeof load === "string" && load !== this.accepted && load !== this.asking;
  }

  /** A hello said `load`: the value to ask the daemon about, or null for
   * one no page can have. Whatever document was there before is gone. */
  ask(load: unknown): string | null {
    // The document asked about may ask again (`clax:greet`): not left.
    if (this.asking === load) this.asking = null;
    this.leave();
    if (typeof load !== "string" || !/^[\w.-]{1,256}$/.test(load) || this.spent.has(load)) return null;
    return this.asking = load;
  }

  /** The daemon answered for `load`: whether its document is now the page
   * shown. Not when it left meanwhile, or another greeted. */
  answered(load: string, known: boolean): boolean {
    if (this.asking !== load) return false;
    this.asking = null;
    if (!known) return false;
    this.accepted = load;
    return true;
  }

  /** The frame loaded a document after the one asked about: its answer no
   * longer opens anything, and it may greet again if it is still there. */
  drop(): void {
    this.asking = null;
  }

  /** The document shown, or asked about, is gone. */
  leave(): void {
    if (this.accepted !== null) this.spent.add(this.accepted);
    if (this.asking !== null) this.spent.add(this.asking);
    this.accepted = this.asking = null;
  }
}
