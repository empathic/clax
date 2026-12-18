// Presence (spec §10, "Presence"): here or away, and where, if shared.
import type { Anchor } from "../../../bridge/src/protocol";
import type { Participants } from "../api";
import { relativeTime } from "../format";
import { anchorLabel } from "../threads";
import type { ViewState } from "./artifact-controller";

export type PresenceView = { public_id: string; display_name: string | null; state: "here" | "away" | "gone"; where: string | null; since: string };
export const AWAY_AFTER_MS = 5 * 60_000;
export const stateFor = (visible: boolean, idleMs: number): "here" | "away" => (visible && idleMs < AWAY_AFTER_MS ? "here" : "away");

// A thread about the whole artifact (anchor kind `artifact`) has no spot to name.
const labelOf = (a: Anchor): string => (a.kind === "artifact" ? "The whole artifact" : anchorLabel(a));

/** Where this viewer is looking: the thread they selected, else the anchor they are writing on. */
export function whereLabel(s: ViewState): string | null {
  const t = s.threads.find(x => x.id === s.selected);
  if (t) return labelOf(t.anchor);
  return s.draft?.anchor ? labelOf(s.draft.anchor) : null;
}

export function personLine(p: PresenceView, now: Date): string {
  if (p.state === "gone") return `last here ${relativeTime(p.since, now)}`;
  if (p.state === "away") return "away";
  return p.where ? `here, looking at ${p.where}` : "here";
}

/** Everyone to list: the artifact's people, then present viewers who never
 * commented (presence supplies their names), then the viewer (`me`), who
 * is here whether or not presence has said so yet: the roster has the
 * viewer from the first render, so presence's answer adds no one late. A
 * gone entry adds no one. */
export function roster(people: Participants["people"], presence: PresenceView[], me: { public_id: string; display_name: string | null } | null = null): Participants["people"] {
  const known = new Set(people.map(p => p.public_id));
  const extra = presence.filter(p => p.state !== "gone" && !known.has(p.public_id)).map(p => ({ public_id: p.public_id, display_name: p.display_name, seen: null }));
  for (const p of extra) known.add(p.public_id);
  const self = me && !known.has(me.public_id) ? [{ public_id: me.public_id, display_name: me.display_name, seen: null }] : [];
  return [...people, ...extra, ...self];
}

/** Public ID → state, for the roster's here and away marks. */
export const presenceMap = (presence: PresenceView[]): Map<string, PresenceView["state"]> => new Map(presence.map(p => [p.public_id, p.state]));

/** The top bar's count of everyone viewing, spectators included (spec
 * 2026-10-11-clax-dev-hosted-design §16.3): said once more than the viewer
 * is, since spectators have no chip. */
export const viewingLabel = (viewing: number | null): string | null => (viewing !== null && viewing > 1 ? `${viewing} viewing` : null);
