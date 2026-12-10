// "Publish anyway" (the Pack API reference, 9.2): a publish this shell made
// (a fork) was refused `tests_inconclusive`, because its packs' tests could
// not be decided on this machine. The refusal names each such pack with the
// route that accepts its undecided tests for the clax
// (`PUT /api/artifacts/<id>/pack-tests/<hash>`); the person may accept them
// and publish again. What the offer holds, the words it asks with, and the
// write. A pack's name is its author's text, shown as text.
import { getToken } from "../api";
import { failureText, readError } from "../trouble";

/** One pack of a publish refused `tests_inconclusive` that may be published
 * anyway: its name, its hash, and the route that accepts it. */
export type Undecided = { pack: string; hash: string; path: string };

const ACCEPT_PATH = /^\/api\/artifacts\/[A-Za-z0-9]+\/pack-tests\/sha256:[0-9a-f]{64}$/;

/** The packs a `tests_inconclusive` refusal's error object offers to
 * publish anyway (each with an `accept` of method `PUT` on this daemon's
 * `/api/artifacts/<id>/pack-tests/<hash>`); none for any other refusal, or
 * one that names no accept route (a new clax). */
export function undecidedOf(error: unknown): Undecided[] {
  const e = error as { code?: unknown; packs?: unknown } | null;
  if (!e || e.code !== "tests_inconclusive" || !Array.isArray(e.packs)) return [];
  const out: Undecided[] = [];
  for (const p of e.packs as { pack?: unknown; hash?: unknown; accept?: { method?: unknown; path?: unknown } }[]) {
    const path = p?.accept?.path;
    if (p?.accept?.method !== "PUT" || typeof path !== "string" || !ACCEPT_PATH.test(path)) continue;
    if (typeof p.pack !== "string" || typeof p.hash !== "string") continue;
    out.push({ pack: p.pack, hash: p.hash, path });
  }
  return out;
}

/** What "publish anyway" asks before it accepts `packs`' undecided tests. */
export function anywayWords(packs: Undecided[]): string {
  const names = packs.map(p => `“${p.pack}”`).join(", ");
  return `The tests of ${packs.length === 1 ? "the pack" : "the packs"} ${names} could not be decided on this machine (they ran out of time or computing power, or no sandbox could run them). Publish anyway? The version is then published, and later versions with the same files are too, but ClaxBot runs leave a pack published this way out until its tests pass on this build.`;
}

/** `PUT` each accept route of `packs`: the person's decision to publish them anyway. Rejects with the first refusal's `ApiError`. */
export async function acceptUndecided(packs: Undecided[]): Promise<void> {
  const token = await getToken();
  const headers: Record<string, string> = token ? { authorization: `Bearer ${token}` } : {};
  for (const p of packs) {
    const res = await fetch(p.path, { method: "PUT", headers });
    if (!res.ok) throw await readError(res);
  }
}

/** One offer to publish anyway, while the shell asks the person to confirm. */
export class AnywayOffer {
  /** The packs offered; null once the offer closed (or when the refusal named none). */
  undecided = $state<Undecided[] | null>(null);
  /** Accepting is in flight. */
  busy = $state(false);
  /** Why accepting failed; null before. */
  notice = $state<string | null>(null);

  /** `retry` publishes again once they are accepted (the fork that was refused). */
  constructor(error: unknown, private retry: (() => Promise<void>) | null = null) {
    const packs = undecidedOf(error);
    if (packs.length) this.undecided = packs;
  }

  /** Closes the offer, deciding nothing. */
  decline(): void { this.undecided = null; this.notice = null; this.retry = null; }

  /** Accepts the undecided tests of the packs offered, so a publish of
   * them passes, and publishes again (its `retry`). The offer closes once
   * they are accepted; a refusal stays shown in it. */
  async accept(): Promise<boolean> {
    const packs = this.undecided;
    if (!packs || this.busy) return false;
    this.busy = true;
    try {
      await acceptUndecided(packs);
      const retry = this.retry;
      this.decline();
      await retry?.();
      return true;
    } catch (e) {
      this.notice = failureText("Could not publish anyway", e);
      return false;
    } finally {
      this.busy = false;
    }
  }
}
