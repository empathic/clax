// One view's review of a clax's packs: the daemon's answer, which pack the
// dialog shows, and the approve and withdraw writes. The approval bar
// (PackBar) and the Permissions panel each hold one. A 409
// (`stale_version`) on Approve loads the packs again and keeps the dialog
// open on the pack as the current version now carries it, saying it
// changed: the approval is never sent again on its own. When the current
// version no longer carries the pack, the dialog closes and `gone` says
// nothing was approved.
import { ApiError } from "../api";
import { type PackApprovalsView, type PackView, type Undecided, approvePack, loadPackApprovals, publishAnyway, undecidedOf, waitingPacks, withdrawPack } from "../caps/pack-approval";
import { failureText } from "../trouble";

/** What the dialog says after a 409: the pack shown is not what the current version carries. */
export const STALE = "This pack changed, or a new version was published, while you were reviewing it. What is shown now is what the current version carries. Nothing was approved: review it and approve again.";

export class PackReview {
  view = $state<PackApprovalsView | null>(null);
  /** Why the packs could not be read, null when they were. */
  error = $state<string | null>(null);
  /** The pack the dialog shows, by name; null while it is closed. */
  reviewing = $state<string | null>(null);
  /** An approval or a withdrawal is in flight. */
  busy = $state(false);
  /** What the dialog says above the pack: that it changed (`STALE`), or why the approval failed. */
  notice = $state<string | null>(null);
  /** Said once the dialog closed because the current version no longer carries the pack it showed. */
  gone = $state<string | null>(null);
  /** The packs of a publish refused `tests_inconclusive` that this viewer
   * may publish anyway, while the shell asks them to confirm; null when it
   * does not ask. */
  undecided = $state<Undecided[] | null>(null);
  /** What publishes again once they are accepted (the fork that was refused); null when the publish is not the shell's to make again. */
  private retry: (() => Promise<void>) | null = null;
  /** Why publishing anyway failed, or that it was done; null before. */
  anywayNotice = $state<string | null>(null);
  /** The `name@hash` pairs whose bar "Not now" hid for this view; a new hash shows its bar again. */
  hidden = $state<string[]>([]);
  private asked = 0;

  constructor(readonly id: string) {}

  /** The pack the dialog shows, as the latest answer says it. */
  get pack(): PackView | null { return this.view?.packs.find(p => p.name === this.reviewing) ?? null; }
  /** The packs the bar names: those waiting at the current version's hash, less those "Not now" hid. */
  get barPacks(): PackView[] { return waitingPacks(this.view).filter(p => !this.hidden.includes(`${p.name}@${p.hash}`)); }

  /** Reads the packs again; an answer older than the latest asked for is dropped. */
  async load(): Promise<void> {
    const t = ++this.asked;
    try {
      const v = await loadPackApprovals(this.id);
      if (t === this.asked) { this.view = v; this.error = null; }
    } catch (e) {
      if (t === this.asked) this.error = failureText("Could not load the packs", e);
    }
  }

  review(name: string): void { this.reviewing = name; this.notice = null; this.gone = null; }
  close(): void { this.reviewing = null; this.notice = null; }
  /** Hides the bar for the hash the dialog shows, for this view only. */
  notNow(p: PackView): void { this.hidden = [...this.hidden, `${p.name}@${p.hash}`]; }

  /** Approves the pack the dialog shows, at the version and hash it shows,
   * bringing `threadOps` to thread runs. */
  async approve(threadOps: string[]): Promise<void> {
    const p = this.pack, v = this.view;
    if (!p || !v || this.busy) return;
    this.busy = true;
    try {
      await approvePack(this.id, p.name, v.version, p.hash, threadOps);
      this.close();
      await this.load();
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        await this.load();
        if (this.pack) this.notice = STALE;
        else { this.close(); this.gone = `The current version no longer carries the pack “${p.name}”. Nothing was approved.`; }
      } else this.notice = failureText("Could not approve the pack", e);
    } finally {
      this.busy = false;
    }
  }

  /** Offers to publish anyway the packs a refusal's error object names
   * with an accept route (`tests_inconclusive`); none offers nothing. */
  offer(error: unknown, retry: (() => Promise<void>) | null = null): void {
    const packs = undecidedOf(error);
    if (!packs.length) return;
    this.undecided = packs;
    this.retry = retry;
    this.anywayNotice = null;
  }

  /** Closes the offer, deciding nothing. */
  decline(): void { this.undecided = null; this.anywayNotice = null; this.retry = null; }

  /** Accepts the undecided tests of the packs offered, so a publish of
   * them passes, and publishes again when the shell made the publish (its
   * `retry`). The offer closes once they are accepted; a refusal stays
   * shown in it. */
  async publishAnyway(): Promise<boolean> {
    const packs = this.undecided;
    if (!packs || this.busy) return false;
    this.busy = true;
    try {
      await publishAnyway(packs);
      const retry = this.retry;
      this.decline();
      await retry?.();
      await this.load();
      return true;
    } catch (e) {
      this.anywayNotice = failureText("Could not publish anyway", e);
      return false;
    } finally {
      this.busy = false;
    }
  }

  /** Withdraws every hash of pack `name`; rejects with the refusal. */
  async withdraw(name: string): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      await withdrawPack(this.id, name);
    } finally {
      this.busy = false;
      await this.load();
    }
  }
}
