// The artifact's timeline (spec 2026-11-13, "The model"): every thread read
// as a sequence of facts, walked by one state machine, and the facts of all
// threads and versions merged into lines, oldest first. A thread is listed
// once, under the newest line that concerns it (`here`); each line carries
// how many threads are pending, and how many of those wait on a person,
// just after it. Pure: no DOM, no clock of its own.
import type { Version } from "../api";
import { type Comment, type Thread, type Viewer, resolvedByLabel } from "../threads";
import { agentName } from "./history-model";
import { type Working, agentShown } from "./working-model";

/** A thread's state. Pending: unsent, with-agent, answered, stalled, noted,
 * asked; of those, unsent, answered, stalled and asked wait on a person.
 * Addressed is not pending though the thread is still open. `noted` and
 * `asked` are of a thread an agent opened: `noted` where an agent had the
 * last word, `asked` while an agent's question (`ask`) in it is open,
 * addressed or not. */
export type ThreadState =
  | { kind: "unsent" } | { kind: "with-agent"; working: boolean }
  | { kind: "answered"; agent: string } | { kind: "stalled"; why: "withheld" | "declined" | "no_access" | "agent_ended" }
  | { kind: "noted" } | { kind: "asked" }
  | { kind: "addressed"; v: number } | { kind: "resolved" };
export type LineKind = "version" | "made" | "sent" | "answered" | "followed-up" | "resolved";
export type Line = {
  /** Stable across recomputes: its kind and the first thread, comment, batch or version it stands for. */
  key: string; at: string; kind: LineKind;
  /** A display name, or the agent's name. */
  who: string;
  /** `mine`: the viewer did it. */
  agent: boolean; mine: boolean;
  /** A version's number and note; a batch's size and note. */
  v?: number; note?: string | null; size?: number;
  /** `ids`: the threads the line is about; `here`: of those, the ones whose newest line this is. */
  ids: string[]; here: string[];
  /** The counts over all threads just after this line. */
  pending: number; waiting: number;
};
/** `lines` oldest first; `pending` and `waiting` (thread IDs, now) newest first. */
export type Timeline = { lines: Line[]; pending: string[]; waiting: string[]; stateOf: Map<string, ThreadState> };
/** `me`: the viewer, for "You". */
/** `names`: agents by participant handle, so a version reads as its publisher's name. */
/** `asked`: the threads in which an agent's question to the viewer is open (`ui/asking.svelte.ts`). */
export type TimelineInput = { threads: Thread[]; versions: Version[]; working: Working[]; me?: Viewer | null; names?: ReadonlyMap<string, string>; asked?: ReadonlySet<string> };

export const isWaiting = (s: ThreadState): boolean => s.kind === "unsent" || s.kind === "answered" || s.kind === "stalled" || s.kind === "asked";
export const isPending = (s: ThreadState): boolean => isWaiting(s) || s.kind === "with-agent" || s.kind === "noted";

/** Whether an agent opened the thread. */
const byAgent = (t: Thread): boolean => t.comments[0]?.author_kind === "agent";

/** The delivery states in which the card asks a person to act. */
const STALLED = new Set(["withheld", "declined", "no_access", "agent_ended"]);

type Fact =
  | { at: string; kind: "made"; c: Comment | undefined }
  | { at: string; kind: "sent"; batch: string; first: boolean }
  | { at: string; kind: "person"; c: Comment }
  | { at: string; kind: "agent"; c: Comment }
  | { at: string; kind: "addressed"; v: number }
  | { at: string; kind: "resolved"; by: string; line: boolean };
/** A line before folding and merging. */
type Raw = Omit<Line, "here" | "pending" | "waiting">;

/** `list` sorted by `at` (ISO strings), equal times keeping their order. */
const byAt = <T extends { at: string }>(list: T[]): T[] => [...list].sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : 0));

/** A thread's facts: made first, then the others in time order; at equal
 * times: sent, a person's comment, an agent's, addressed, resolved. A fact
 * timed before the first comment (a send) still follows it. A version
 * number no known version has is skipped. */
function factsOf(t: Thread, versionAt: Map<number, string>): Fact[] {
  const [first, ...rest] = t.comments;
  const made: Fact = { at: first?.created_at ?? t.created_at, kind: "made", c: first };
  const out: Fact[] = [];
  (t.sends ?? []).forEach((s, i) => out.push({ at: s.sent_at, kind: "sent", batch: s.batch_id, first: i === 0 }));
  for (const c of rest) if (c.author_kind !== "agent") out.push({ at: c.created_at, kind: "person", c });
  for (const c of rest) if (c.author_kind === "agent") out.push({ at: c.created_at, kind: "agent", c });
  for (const n of t.addressed_in ?? []) { const at = versionAt.get(n); if (at !== undefined) out.push({ at, kind: "addressed", v: n }); }
  if (t.status === "resolved" && t.resolved_at) out.push({ at: t.resolved_at, kind: "resolved", by: t.resolved_by ?? "", line: true });
  const sorted = [made, ...byAt(out)];
  // A resolve with no time is placed after the thread's latest fact and writes no line.
  if (t.status === "resolved" && !t.resolved_at) sorted.push({ at: sorted.reduce((m, f) => (f.at > m ? f.at : m), ""), kind: "resolved", by: t.resolved_by ?? "", line: false });
  return sorted;
}

/** A thread's state after each of its facts, and the lines its facts write
 * (sends and addresses are written by their batch's and version's lines). */
function walk(t: Thread, facts: Fact[], implicit: boolean, me: Viewer | null | undefined): { steps: { at: string; s: ThreadState }[]; lines: Raw[] } {
  // A stretch runs from one person's comment to the next; an agent's comment
  // in a stretch that holds an address is that version's answer.
  const stretchAddressed: boolean[] = [];
  let seg = -1;
  for (const f of facts) {
    if (f.kind === "made" || f.kind === "person") stretchAddressed[++seg] = false;
    else if (f.kind === "addressed") stretchAddressed[seg] = true;
  }
  const mine = (c: Comment | undefined) => !!me && !!c?.author_public_id && c.author_public_id === me.public_id;
  const steps: { at: string; s: ThreadState }[] = [];
  const lines: Raw[] = [];
  let s: ThreadState = { kind: "unsent" };
  let sent = false, answered = false, resolved = false;
  seg = -1;
  for (const f of facts) {
    switch (f.kind) {
      case "made":
        seg++; answered = false; sent = implicit;
        s = implicit ? { kind: "with-agent", working: false } : byAgent(t) ? { kind: "noted" } : { kind: "unsent" };
        // A thread with no comment has no one who made it: no line.
        if (f.c) lines.push({ key: `made:${t.id}`, at: f.at, kind: "made", who: f.c.author_kind === "agent" ? agentShown(f.c.agent?.name ?? f.c.author_name, f.c.via_harness ?? undefined) : f.c.author_name, agent: f.c.author_kind === "agent", mine: mine(f.c), ids: [t.id] });
        break;
      case "sent":
        sent = true; s = { kind: "with-agent", working: false };
        break;
      case "person":
        seg++; answered = false;
        s = sent ? { kind: "with-agent", working: false } : { kind: "unsent" };
        lines.push({ key: `followed-up:${f.c.id}`, at: f.at, kind: "followed-up", who: f.c.author_name, agent: false, mine: mine(f.c), ids: [t.id] });
        break;
      case "agent": {
        if (stretchAddressed[seg] || answered) break;
        answered = true;
        const agent = agentShown(f.c.agent?.name ?? agentName(f.c.via_harness), f.c.via_harness ?? undefined);
        s = byAgent(t) ? { kind: "noted" } : { kind: "answered", agent };
        lines.push({ key: `answered:${f.c.id}`, at: f.at, kind: "answered", who: agent, agent: true, mine: false, ids: [t.id] });
        break;
      }
      case "addressed":
        s = { kind: "addressed", v: f.v };
        break;
      case "resolved":
        s = { kind: "resolved" };
        resolved = true;
        if (f.line) lines.push({ key: `resolved:${t.id}`, at: f.at, kind: "resolved", who: f.by.startsWith("agent:") ? agentShown(resolvedByLabel(f.by, me, t.resolved_by_name), f.by.slice(6)) : resolvedByLabel(f.by, me, t.resolved_by_name), agent: f.by.startsWith("agent:"), mine: !!me && f.by === `viewer:${me.public_id}`, ids: [t.id] });
        break;
    }
    // A thread still resolved stays so: a later fact writes its line but
    // changes no state.
    if (resolved) s = { kind: "resolved" };
    steps.push({ at: f.at, s });
  }
  return { steps, lines };
}

/** The thread's state now: the walk's last state (a thread sent with no
 * send recorded, as a ClaxBot run's take, is with the agent from the walk's
 * start), refined only while it is with the agent (`working` while a
 * working record lists it, stalled while its delivery waits on a person)
 * and, in a thread an agent opened, while an agent has it or had the last
 * word, or a version addressed it: asked while an agent's question in it is
 * open.
 * Every thread this calls unsent is one `unsent()` (`batch-model.ts`)
 * lists: it is open and never sent. A never-sent thread a version
 * addressed is addressed. */
function present(t: Thread, last: ThreadState, working: Set<string>, asked: ReadonlySet<string> | undefined): ThreadState {
  if (last.kind === "addressed" && byAgent(t) && asked?.has(t.id)) return { kind: "asked" };
  if (last.kind !== "with-agent" && last.kind !== "noted") return last;
  const fs = t.feedback_state?.state;
  if (last.kind === "with-agent" && fs && STALLED.has(fs)) return { kind: "stalled", why: fs as "withheld" | "declined" | "no_access" | "agent_ended" };
  if (byAgent(t) && asked?.has(t.id)) return { kind: "asked" };
  if (last.kind === "noted") return last;
  return { kind: "with-agent", working: working.has(t.id) };
}

/** At equal times a version comes first, then a made line, then the rest:
 * a made line never follows the send that stands for it. */
const RANK: Partial<Record<LineKind, number>> = { version: 0, made: 1 };
const rank = (k: LineKind) => RANK[k] ?? 2;
const linesByAt = (list: Raw[]): Raw[] => [...list].sort((a, b) => (a.at < b.at ? -1 : a.at > b.at ? 1 : rank(a.kind) - rank(b.kind)));

const MERGES = new Set<LineKind>(["made", "followed-up", "resolved"]);

export function timeline(i: TimelineInput): Timeline {
  const known = new Set(i.threads.map(t => t.id));
  const versionAt = new Map(i.versions.map(v => [v.n, v.created_at]));
  const working = new Set(i.working.flatMap(w => w.thread_ids));

  const raw: Raw[] = [];
  const versionLine = new Map<number, Raw>();
  for (const v of [...i.versions].sort((a, b) => a.n - b.n)) {
    const line: Raw = { key: `version:${v.n}`, at: v.created_at, kind: "version", who: agentShown((v.agent && i.names?.get(v.agent)) || v.agent_name || agentName(v.agent_harness), v.agent_harness ?? undefined), agent: true, mine: false, v: v.n, note: v.note ?? null, ids: (v.addresses ?? []).filter(id => known.has(id)) };
    versionLine.set(v.n, line);
    raw.push(line);
  }
  const batchLine = new Map<string, Raw>();
  // By a sent line's key: the threads whose first send it is.
  const firstSends = new Map<string, Set<string>>();
  const steps = new Map<string, { at: string; s: ThreadState }[]>();
  const stateOf = new Map<string, ThreadState>();
  for (const t of i.threads) {
    const facts = factsOf(t, versionAt);
    const implicit = t.sent_to_agent && !t.sends?.length;
    const w = walk(t, facts, implicit, i.me);
    steps.set(t.id, w.steps);
    raw.push(...w.lines);
    for (const f of facts) {
      if (f.kind === "addressed") {
        const line = versionLine.get(f.v);
        if (line && !line.ids.includes(t.id)) line.ids.push(t.id);
      } else if (f.kind === "sent") {
        const b = t.sends?.find(x => x.batch_id === f.batch);
        let line = batchLine.get(f.batch);
        if (!line && b) {
          line = { key: `sent:${f.batch}`, at: b.sent_at, kind: "sent", who: b.sent_by, agent: false, mine: !!i.me?.display_name && i.me.display_name === b.sent_by, size: b.size, note: b.note, ids: [] };
          batchLine.set(f.batch, line);
          raw.push(line);
        }
        if (!line) continue;
        if (f.at > line.at) line.at = f.at;
        if (!line.ids.includes(t.id)) line.ids.push(t.id);
        if (f.first) firstSends.set(line.key, (firstSends.get(line.key) ?? new Set()).add(t.id));
      }
    }
    stateOf.set(t.id, present(t, w.steps.at(-1)?.s ?? { kind: "unsent" }, working, i.asked));
  }

  // A made line directly before its thread's first send (with only other
  // such made lines between) is folded into the sent line.
  const sorted = linesByAt(raw);
  const dropped = new Set<Raw>();
  sorted.forEach((line, k) => {
    if (line.kind !== "sent") return;
    for (let j = k - 1; j >= 0 && sorted[j].kind === "made" && firstSends.get(line.key)?.has(sorted[j].ids[0]); j--) dropped.add(sorted[j]);
  });
  // Adjacent made, followed-up and resolved lines of one author merge; the
  // merged line keeps the first one's key.
  const merged: Raw[] = [];
  for (const line of sorted) {
    if (dropped.has(line)) continue;
    const prev = merged.at(-1);
    if (prev && MERGES.has(line.kind) && prev.kind === line.kind && prev.who === line.who && prev.agent === line.agent && prev.mine === line.mine) {
      for (const id of line.ids) if (!prev.ids.includes(id)) prev.ids.push(id);
      if (line.at > prev.at) prev.at = line.at;
      continue;
    }
    merged.push({ ...line, ids: [...line.ids] });
  }

  const newest = new Map<string, number>();
  merged.forEach((line, k) => { for (const id of line.ids) newest.set(id, k); });
  // The counts after each line, in one sweep: every thread's steps in time
  // order, applied up to each line's time. A step takes effect once every
  // step before it in its thread has (its time is the latest so far), and
  // the lines' times only grow.
  const changes: { at: string; id: string; s: ThreadState }[] = [];
  for (const [id, list] of steps) {
    let at = "";
    for (const st of list) { if (st.at > at) at = st.at; changes.push({ at, id, s: st.s }); }
  }
  const sweep = byAt(changes);
  const now = new Map<string, ThreadState>();
  let pending = 0, waiting = 0, next = 0;
  const lines: Line[] = merged.map((line, k) => {
    for (; next < sweep.length && sweep[next].at <= line.at; next++) {
      const { id, s } = sweep[next];
      const was = now.get(id);
      if (was && isPending(was)) pending--;
      if (was && isWaiting(was)) waiting--;
      if (isPending(s)) pending++;
      if (isWaiting(s)) waiting++;
      now.set(id, s);
    }
    return { ...line, here: line.ids.filter(id => newest.get(id) === k), pending, waiting };
  });

  // Newest first: by the thread's newest line, then its newest fact.
  const lastAt = (id: string) => steps.get(id)?.at(-1)?.at ?? "";
  const order = i.threads.map(t => t.id).sort((a, b) => (newest.get(b) ?? -1) - (newest.get(a) ?? -1) || (lastAt(a) < lastAt(b) ? 1 : lastAt(a) > lastAt(b) ? -1 : 0));
  return {
    lines,
    pending: order.filter(id => isPending(stateOf.get(id)!)),
    waiting: order.filter(id => isWaiting(stateOf.get(id)!)),
    stateOf,
  };
}

const count = (n: number, what: string) => (n === 1 ? `a ${what}` : `${n} ${what}s`);

/** The line's words, and a second row when it has one (a batch's note). */
export function lineText(l: Line, stateOf: Map<string, ThreadState>): { text: string; sub?: string } {
  const who = l.mine ? "You" : l.who;
  switch (l.kind) {
    case "version": return { text: `v${l.v} · ${l.note || `published by ${l.who}`}` };
    case "made": {
      // Its comments' state now: all unsent, some, or none.
      const unsent = l.ids.filter(id => stateOf.get(id)?.kind === "unsent").length;
      const nobody = !unsent ? "" : unsent === l.ids.length ? ", sent to no one" : `, ${unsent} not sent`;
      return { text: (l.ids.length > 1 ? `${who} made ${l.ids.length} comments` : `${who} commented`) + nobody };
    }
    case "sent": {
      const text = `${who} sent ${count(l.size ?? l.ids.length, "comment")}`;
      return l.note ? { text, sub: l.note } : { text };
    }
    case "answered": return { text: `${who} replied` };
    case "followed-up": return { text: l.ids.length > 1 ? `${who} replied on ${l.ids.length} comments` : `${who} replied` };
    case "resolved": return { text: `${who} resolved ${count(l.ids.length, "comment")}` };
  }
}

const STALLED_WORDS = { withheld: "needs approval", declined: "declined", no_access: "no access", agent_ended: "no agent" } as const;
const STALLED_HINTS = {
  withheld: "Held until it is approved for the agent",
  declined: "Its approval was declined: the agent cannot see it",
  no_access: "The agent no longer has access to it",
  agent_ended: "The agent it went to has ended",
} as const;

/** The tone of a row's state pill: `act`, the viewer's move (the only one
 * in the notification colour); `agent`, with an agent; `quiet`, done. */
export type RowTone = "act" | "agent" | "quiet";

/** The thread's state as a pill shows it, never a control: its words (a
 * state, not a verb, so it does not read as a button), whether it asks the
 * viewer to act, its tone, and `hint`, what it means, for its title. */
export function rowStatus(s: ThreadState): { text: string; act: boolean; tone: RowTone; hint: string } {
  switch (s.kind) {
    case "addressed": return { text: `✓ v${s.v}`, act: false, tone: "quiet", hint: `Addressed in version ${s.v}` };
    case "unsent": return { text: "not sent", act: true, tone: "act", hint: "No agent has this thread yet. Send it below, or mention one with @" };
    case "answered": return { text: "needs reply", act: true, tone: "act", hint: `${s.agent} answered. It waits on your reply` };
    case "asked": return { text: "needs answer", act: true, tone: "act", hint: "An agent asked you a question here. It waits on your answer" };
    case "noted": return { text: "note", act: false, tone: "quiet", hint: "An agent wrote this, with no question open for you" };
    case "with-agent": return s.working
      ? { text: "working", act: false, tone: "agent", hint: "An agent is working on it" }
      : { text: "sent", act: false, tone: "agent", hint: "Sent to an agent, which has not answered yet" };
    case "stalled": return { text: STALLED_WORDS[s.why], act: true, tone: "act", hint: STALLED_HINTS[s.why] };
    case "resolved": return { text: "resolved", act: false, tone: "quiet", hint: "Resolved" };
  }
}

/** `date`: the local day, `YYYY-MM-DD`. */
export type Day = { label: string; date: string; lines: Line[] };   // lines newest first

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const two = (n: number) => String(n).padStart(2, "0");
/** `d`'s local day, as `Day.date`. */
export const dayKey = (d: Date): string =>`${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;

/** The lines grouped by local day, newest day first: "Today", "Yesterday",
 * else weekday and date ("Tuesday 10 Nov", with the year when it is not
 * `now`'s). */
export function days(lines: Line[], now: Date): Day[] {
  const today = dayKey(now);
  const yesterday = dayKey(new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1));
  const out: Day[] = [];
  for (const l of byAt(lines).reverse()) {
    const d = new Date(l.at);
    const date = dayKey(d);
    let day = out.at(-1);
    if (day?.date !== date) {
      const label = date === today ? "Today" : date === yesterday ? "Yesterday"
        : `${WEEKDAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]}${d.getFullYear() === now.getFullYear() ? "" : ` ${d.getFullYear()}`}`;
      day = { label, date, lines: [] };
      out.push(day);
    }
    day.lines.push(l);
  }
  return out;
}

/** A folded day's name at `now`: "Today", "Yesterday", the weekday within
 * the last six days, else the short date in the viewer's locale ("Nov 6",
 * with the year when it is not `now`'s), since a weekday names two days a
 * week apart alike. */
function dayName(date: string, now: Date): string {
  const [y, m, n] = date.split("-").map(Number);
  const d = new Date(y, m - 1, n);
  const ago = Math.round((new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() - d.getTime()) / 86_400_000);
  if (ago <= 0) return "Today";
  if (ago === 1) return "Yesterday";
  if (ago <= 6) return WEEKDAYS[d.getDay()];
  return d.toLocaleDateString([], { month: "short", day: "numeric", ...(y === now.getFullYear() ? {} : { year: "numeric" }) });
}

/** A folded day's summary at `now`: "Thursday · 3 versions · 7 addressed",
 * then its comments and resolves; a part that would be 0 is left out. */
export function daySummary(d: Day, now: Date): string {
  const name = dayName(d.date, now);
  const of = (k: LineKind) => d.lines.filter(l => l.kind === k);
  const versions = of("version");
  const addressed = new Set(versions.flatMap(l => l.ids)).size;
  const comments = of("made").reduce((n, l) => n + l.ids.length, 0);
  const resolved = of("resolved").reduce((n, l) => n + l.ids.length, 0);
  const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;
  const parts = [versions.length ? plural(versions.length, "version") : "", addressed ? `${addressed} addressed` : "", comments ? plural(comments, "comment") : "", resolved ? `${resolved} resolved` : ""];
  return [name, ...parts.filter(Boolean)].join(" · ");
}
