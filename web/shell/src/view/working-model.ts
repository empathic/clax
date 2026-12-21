// The working signal as Echo shows it (spec §8, "Working"): pure functions
// over the daemon's working views, shared by the top bar, the gallery, the
// sidebar, the pins and the capability.
import type { Participants } from "../api";
import { shownName } from "./agent-display";
import { agentLabel } from "./mention-model";

export type Working = { key: string; agent: string; harness: string; name?: string | null; message: string | null; thread_ids: string[]; background_thread_ids?: string[]; started_at: string; last_heartbeat: string };
export type AgentView = Participants["agents"][number];
export type SummaryInput = { working: Working[]; names: Map<string, string>; mine: Set<string>; open: number; idle: string[]; addressed: string | null; published: number | null; rally: boolean; now: Date; live?: boolean };
export type Summary = { line1: string; agent: boolean; line2: string; elapsed: string | null };

const LABELS: Record<string, string> = { claude: "Claude Code", codex: "Codex", grok: "Grok Build", antigravity: "Antigravity", pi: "Pi", app: "Clax" };
/** The harness as a product name ("Claude Code"), for the page capability. */
export const harnessLabel = (h: string): string => LABELS[h] ?? h;

/** The name the shell shows for an agent of harness `h`: the harness itself
 * ("claude"), except the Clax app's agent (harness `app`), shown "Clax". */
export const harnessName = (h: string): string => (h === "app" ? LABELS.app : h);

/** An agent as a person reads it, from its shown name (`agentNames`,
 * `withPeople`): its handle, `@claude`, for a name of an agent name's form,
 * with what the shell adds after it kept ("@claude · via Sam's Clax",
 * "@claude (Sam's)", "@claude 1a2b"); the Clax app's agent and a harness
 * label stay as they are. */
export function agentShown(name: string, harness?: string): string {
  if (harness === "app") return name;
  const m = /^(\S+)((?: · via .*| \(.*\)| [0-9a-z]{4})*)$/.exec(name);
  return m ? agentLabel(m[1]) + m[2] : name;
}
/** Working record `w`'s agent, as a person reads it. */
const workerOf = (w: Working, names: Map<string, string>) => agentShown(names.get(w.agent) ?? harnessName(w.harness), w.harness);

export function newestFirst(list: Working[]): Working[] {
  return [...list].sort((a, b) => b.started_at.localeCompare(a.started_at) || b.key.localeCompare(a.key));
}

/** `next` when it names other agents than `prev`, else `prev`: a derived that returns it
 * keeps its value, so what reads it (the timeline) is not computed again for an equal map. */
export function sameNames<M extends ReadonlyMap<string, string> | undefined>(prev: M | undefined, next: M): M {
  if (!prev || !next || prev.size !== next.size) return next;
  for (const [k, v] of next) if (prev.get(k) !== v) return next;
  return prev;
}

/** Handle → name: its agent name (spec 2026-10-08 §11), else the harness, with the handle's first four hex digits when two agents share it. The Clax app's agent (harness `app`) is "Clax" whatever its session's name, and never takes the digits. */
export function agentNames(list: Working[], agents: AgentView[]): Map<string, string> {
  const named = (name: string | null | undefined, h: string) => (h === "app" ? harnessName(h) : name || harnessName(h));
  const all = new Map<string, string>(agents.map(a => [a.handle, shownName(named(a.name, a.harness), a.via)]));
  for (const w of list) if (!all.has(w.agent)) all.set(w.agent, named(w.name, w.harness));
  const apps = new Set([...agents.filter(a => a.harness === "app").map(a => a.handle), ...list.filter(w => w.harness === "app").map(w => w.agent)]);
  const count = new Map<string, number>();
  for (const h of all.values()) count.set(h, (count.get(h) ?? 0) + 1);
  return new Map([...all].map(([handle, h]) => [handle, !apps.has(handle) && (count.get(h) ?? 0) > 1 ? `${h} ${handle.slice(2, 6)}` : h]));
}

export function clock(since: string, now: Date): string {
  const s = Math.max(0, Math.floor((now.getTime() - new Date(since).getTime()) / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
}

export const workingThreads = (list: Working[]) => new Set(list.flatMap(w => w.thread_ids));
const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;

/** `names` for a one-line summary: the first two, else the first and how many more. */
export function fewNames(names: string[]): string {
  return names.length <= 2 ? names.join(", ") : `${names[0]} and ${names.length - 1} more`;
}

export function summary(i: SummaryInput): Summary {
  // Past two, the count alone: a long name would hide it behind the ellipsis.
  const idle = !i.idle.length ? "" : i.idle.length <= 2 ? ` · ${i.idle.join(", ")} idle` : ` · ${i.idle.length} agents idle`;
  const list = newestFirst(i.working);
  if (list.length) {
    const who = fewNames([...new Set(list.map(w => workerOf(w, i.names)))]);
    const threads = workingThreads(list);
    const line1 = list.length === 1 && list[0].message ? `${who}: ${list[0].message}` : threads.size ? `${who} working on ${threads.size}` : `${who} working`;
    const mine = [...threads].filter(t => i.mine.has(t)).length;
    const line2 = (mine && mine === threads.size ? "all yours" : mine ? `${mine} yours` : plural(i.open, "open thread")) + idle;
    return { line1, agent: true, line2, elapsed: clock(list[0].started_at, i.now) };
  }
  if (i.published !== null) return { line1: `v${i.published} ${i.live ? "snapshot taken" : "published"}`, agent: false, line2: "reload to see it", elapsed: null };
  if (i.addressed) return { line1: i.addressed, agent: false, line2: "yours, not looked at yet", elapsed: null };
  return { line1: "Nobody working", agent: false, line2: plural(i.open, "open thread") + idle + (i.rally ? " · rally of 10" : ""), elapsed: null };
}

export function threadMarker(list: Working[], threadId: string, names: Map<string, string>): { text: string; since: string } | null {
  const w = newestFirst(list).find(x => x.thread_ids.includes(threadId));
  if (!w) return null;
  const where = w.background_thread_ids?.includes(threadId) ? " in the background" : "";
  return { text: `${workerOf(w, names)} is working on it${where}`, since: w.started_at };
}

export function threadAgent(list: Working[], threadId: string, names: Map<string, string>): string | null {
  const w = newestFirst(list).find(x => x.thread_ids.includes(threadId));
  return w ? workerOf(w, names) : null;
}

/** Threads `ids` as the working lines name them: "#1 and #3" while all of
 * them have numbers and there are three or fewer, by number (each with
 * `mark`'s suffix), else "4 threads". */
function threadRefs(ids: string[], numbers: Map<string, number>, mark: (t: string) => string = () => ""): string {
  const numbered = ids.filter(t => numbers.has(t));
  if (numbered.length !== ids.length || numbered.length > 3) return plural(ids.length, "thread");
  const parts = numbered.sort((a, b) => numbers.get(a)! - numbers.get(b)!).map(t => `#${numbers.get(t)}${mark(t)}`);
  return parts.length > 1 ? `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}` : parts[0];
}

export function stripText(w: Working, names: Map<string, string>, numbers: Map<string, number>, mine: Set<string>): string {
  const who = workerOf(w, names);
  if (w.message) return `${who}: ${w.message}`;
  if (!w.thread_ids.length) return `${who} is working`;
  return `${who} is working on ${threadRefs(w.thread_ids, numbers, t => (mine.has(t) ? " (yours)" : ""))}`;
}

/** The top bar's working token for `list` (newest first): the newest
 * record's agent (`agent`, as a person reads it `who`), the short label
 * beside its token ("on #4", "on 3" for several threads, "" for none), its
 * message, the elapsed time since that record started, the whole sentence
 * as the drawer's working strip says it, without its "is" and "(yours)"
 * ("@claude working on #1 and #3: Rebuilding the chart"), and how many
 * other agents work. */
export type BarWork = { agent: string; who: string; label: string; message: string | null; elapsed: string; text: string; others: number };

/** The top bar's working token for `list`, or null while nobody works. */
export function barWork(list: Working[], names: Map<string, string>, numbers: Map<string, number>, now: Date): BarWork | null {
  const recs = newestFirst(list);
  if (!recs.length) return null;
  const agent = recs[0].agent;
  const mine = recs.filter(w => w.agent === agent);
  const who = workerOf(recs[0], names);
  const ids = [...workingThreads(mine)];
  const label = !ids.length ? "" : ids.length === 1 && numbers.has(ids[0]) ? `on #${numbers.get(ids[0])}` : `on ${ids.length}`;
  const message = mine.find(w => w.message)?.message ?? null;
  const on = ids.length ? ` on ${threadRefs(ids, numbers)}` : "";
  return { agent, who, label, message, elapsed: clock(recs[0].started_at, now), text: `${who} working${on}${message ? `: ${message}` : ""}`, others: new Set(recs.map(w => w.agent)).size - 1 };
}

export function chips(list: Working[], names: Map<string, string>): string[] {
  return newestFirst(list).map(w => (w.thread_ids.length ? `${workerOf(w, names)} working on ${w.thread_ids.length}` : `${workerOf(w, names)} working`));
}

/** An agent's person's name mid-sentence: the daemon names an unnamed owner "The
 * owner", which reads "the owner" there. */
export const midName = (name: string): string => (name === "The owner" ? "the owner" : name);
/** A person's name as a possessive mid-sentence: "Sam's", "the owner's". */
export const whose = (name: string): string => `${midName(name)}'s`;
