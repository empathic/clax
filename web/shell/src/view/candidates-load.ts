// The artifact view's reads of its candidates (proposed versions), loaded
// on first use off the artifact entry (`artifact-stream.ts`).
import type { ArtifactEvent } from "../events";
import { readJson } from "../trouble";
import type { ArtifactController } from "./artifact-controller";
import { type CandidateBrief, type CandidateEvent, onCandidateEvent } from "./candidates-model";

/** The artifact's candidates the version menu shows, newest first: those
 * checking, and those refused whose files are still kept (`kept=true`). */
export async function getCandidates(id: string): Promise<CandidateBrief[]> {
  return (await readJson<{ candidates: CandidateBrief[] }>(await fetch(`/api/artifacts/${id}/candidates?kept=true`))).candidates;
}

/** Each view's candidates reads: the ticket of its newest change (a read
 * started, or an event applied), and whether a read is in flight. */
const candidateReads = new WeakMap<ArtifactController, { ticket: number; reading: boolean }>();
function readsOf(c: ArtifactController): { ticket: number; reading: boolean } {
  let r = candidateReads.get(c);
  if (!r) candidateReads.set(c, (r = { ticket: 0, reading: false }));
  return r;
}

/** Reads the artifact's candidates into the view; a refusal (a reader who
 * may not list them) leaves none, and the answer to a read older than the
 * view's newest change (another read, or an event applied since it
 * started) is dropped. */
export function loadCandidates(c: ArtifactController): void {
  const r = readsOf(c);
  const t = ++r.ticket;
  r.reading = true;
  getCandidates(c.id).then(list => {
    if (t !== r.ticket) return;
    r.reading = false;
    if (!c.disposed) c.set({ candidates: list });
  }, () => { if (t === r.ticket) r.reading = false; });
}

/** A candidate's progress: its line follows the event's state and counts
 * at once, and the list is read again as `onCandidateEvent` says (a
 * candidate that settled, one the view does not hold, or a read in flight
 * whose answer, which may predate the event, is dropped). */
export function followCandidate(c: ArtifactController, e: Extract<ArtifactEvent, { type: "candidate" }>): void {
  const r = readsOf(c);
  const { next, reread } = onCandidateEvent(c.state.get().candidates, e, r.reading);
  if (next) {
    r.ticket++;
    r.reading = false;
    c.set({ candidates: next });
  }
  if (reread) loadCandidates(c);
}

export type { CandidateBrief, CandidateEvent };
