// Proposed versions in the artifact view
// (docs/superpowers/specs/2026-12-03-proposed-versions-design.md, "What
// the person sees"): a candidate is an update proposed on a base version
// that the checks registered with Clax decide before it is published. The
// view shows, above the current version, each candidate still checking
// ("Proposed by Ada · checking, 3 of 5 checks") and each refused one whose
// files are still kept, with its reason and the check that refused it.
// Pure: no DOM, no fetch.

import type { Thread } from "../threads";

/** A candidate as `GET /api/artifacts/<id>/candidates` lists it. */
export type CandidateBrief = {
  id: string;
  state: "checking" | "published" | "refused";
  base: number;
  version_n: number | null;
  reason: string | null;
  /** Who proposed it: `*owner`, a person's public ID, or none. */
  person: string | null;
  created_at: string;
  settled_at: string | null;
  url: string;
  checks_done: number;
  checks_total: number;
  files_kept: boolean;
  files_withheld?: number;
  /** The name of the first check that refused it. */
  refused_by?: string;
};

/** The `candidate` event's fields. */
export type CandidateEvent = { candidate_id: string; state: CandidateBrief["state"]; checks_done: number; checks_total: number };

/** What a refusal's code says, as a phrase. */
export function reasonText(reason: string | null): string {
  switch (reason) {
    case "check_failed": return "a check failed";
    case "check_inconclusive": return "a check could not decide";
    case "conflict": return "another version was published first";
    case "credits_exhausted": return "its checks could not be paid for";
    case "candidate_changed": return "its files changed after it was proposed";
    case null: return "refused";
    default: return reason.replace(/_/g, " ");
  }
}

/** `checks_done` of `checks_total` as words: "3 of 5 checks". */
export function checksText(done: number, total: number): string {
  return `${done} of ${total} ${total === 1 ? "check" : "checks"}`;
}

/** A candidate's line above the current version: who proposed it and
 * where it is, `who` naming its proposer. */
export function candidateLine(c: CandidateBrief, who: string): { title: string; sub: string; tone: "checking" | "refused" | "published" } {
  const title = `Proposed by ${who}`;
  if (c.state === "checking") return { title, sub: `checking, ${checksText(c.checks_done, c.checks_total)}`, tone: "checking" };
  if (c.state === "published") return { title, sub: `published as v${c.version_n ?? "?"}`, tone: "published" };
  const by = c.refused_by ? ` (${c.refused_by})` : "";
  return { title, sub: `not published: ${reasonText(c.reason)}${by}`, tone: "refused" };
}

/** Who reads a candidate's line: their public ID (`me`), whether they are
 * the owner (whom the store records as `*owner`, whatever their public
 * ID), and the display names known by public ID. */
export type Viewer = { me: string | null; owner: boolean; names?: ReadonlyMap<string, string> };

/** Who proposed a candidate, as its line names them: "you" for the
 * viewer, "the owner", the person's display name when the viewer knows
 * it, else their public ID; "Clax" when no person did. */
export function whoProposed(person: string | null, viewer: Viewer): string {
  if (person === null) return "Clax";
  if (person === viewer.me || (person === "*owner" && viewer.owner)) return "you";
  if (person === "*owner") return "the owner";
  return viewer.names?.get(person) || person;
}

/** The display names of the people who commented on `threads`, by
 * public ID: whom a candidate's line can name. */
export function namesOf(threads: readonly Thread[]): Map<string, string> {
  const names = new Map<string, string>();
  for (const t of threads) {
    for (const c of t.comments) {
      if (c.author_kind === "viewer" && c.author_public_id && c.author_name) names.set(c.author_public_id, c.author_name);
    }
  }
  return names;
}

/** The candidates shown above the current version: those checking, then
 * the refused ones whose files are still kept, each newest first; a
 * published one is a version now and is not shown. */
export function shownCandidates(list: readonly CandidateBrief[]): CandidateBrief[] {
  const newest = (a: CandidateBrief, b: CandidateBrief) => (a.created_at < b.created_at ? 1 : a.created_at > b.created_at ? -1 : 0);
  const checking = list.filter(c => c.state === "checking").sort(newest);
  const refused = list.filter(c => c.state === "refused" && c.files_kept).sort(newest);
  return [...checking, ...refused];
}

/** `list` with event `e` applied: the candidate's state and counts, or
 * null when the event names a candidate the list does not hold (the
 * caller refetches it). */
export function applyCandidateEvent(list: readonly CandidateBrief[], e: CandidateEvent): CandidateBrief[] | null {
  if (!list.some(c => c.id === e.candidate_id)) return null;
  return list.map(c => (c.id === e.candidate_id ? { ...c, state: e.state, checks_done: e.checks_done, checks_total: e.checks_total } : c));
}

/** What a reader of the candidates does on event `e`: shows `next` (the
 * list with the event applied) at once, null when the list does not hold
 * the candidate; and reads the list again (`reread`) when it does not, when
 * the candidate settled (the event carries no reason or refusing check), or
 * when a read is in flight (`reading`), whose answer may predate the event
 * and is to be dropped. */
export function onCandidateEvent(list: readonly CandidateBrief[], e: CandidateEvent, reading: boolean): { next: CandidateBrief[] | null; reread: boolean } {
  const next = applyCandidateEvent(list, e);
  return { next, reread: next === null || reading || e.state !== "checking" };
}

/** Whether any candidate is checking: the version menu marks it. */
export const anyChecking = (list: readonly CandidateBrief[]): boolean => list.some(c => c.state === "checking");
