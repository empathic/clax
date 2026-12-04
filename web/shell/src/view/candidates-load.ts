// The artifact view's reads of its candidates (proposed versions), loaded
// on first use off the artifact entry (`artifact-stream.ts`).
import { readJson } from "../trouble";
import { type CandidateBrief, type CandidateEvent, applyCandidateEvent } from "./candidates-model";

/** The artifact's candidates the version menu shows, newest first: those
 * checking, and those refused whose files are still kept (`kept=true`). */
export async function getCandidates(id: string): Promise<CandidateBrief[]> {
  return (await readJson<{ candidates: CandidateBrief[] }>(await fetch(`/api/artifacts/${id}/candidates?kept=true`))).candidates;
}

export { applyCandidateEvent, type CandidateBrief, type CandidateEvent };
