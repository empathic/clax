// What the collapsed Activity drawer's strip says beyond its counts
// (ui/Rail.svelte, ui/ShellRail.svelte): each version's stretch of the
// strip and what came after it, for that version's fly-out; and, while the
// drawer stays collapsed, what just happened (a comment this viewer posted,
// an agent's reply, a new version), for the box beside the strip. Pure: no
// DOM, no clock.
import type { Version } from "../api";
import type { Thread } from "../threads";
import { agentName } from "./history-model";
import { agentLabel } from "./mention-model";
import { agentShown } from "./working-model";
import type { Line } from "./timeline-model";

/** A version's stretch of the strip: its line, the lines after it up to the
 * next version (newest first), and whether it is the newest version. */
export type Segment = { line: Line; since: Line[]; current: boolean };

/** The versions in `lines` (newest first), newest first, each with the
 * lines that came after it and before the next version. A line older than
 * the oldest version belongs to none. */
export function segments(lines: Line[]): Segment[] {
  const out: Segment[] = [];
  let since: Line[] = [];
  for (const l of lines) {
    if (l.kind !== "version") { since.push(l); continue; }
    out.push({ line: l, since, current: out.length === 0 });
    since = [];
  }
  return out;
}

/** A row of a version's fly-out, under "Since vN": one thread (`id`), shown
 * with its number, its words and its state now, at its newest line in the
 * stretch; or a line of several threads (`ids`), which unfolds them. */
export type FlyRow =
  | { kind: "thread"; key: string; at: string; id: string }
  | { kind: "many"; key: string; at: string; line: Line; ids: string[] };

/** A stretch's lines (`since`, newest first) as its fly-out lists them,
 * newest first: a thread once, at its newest line about it alone (what it
 * needs now says more than "commented" then "replied"); a line of several
 * threads as one row. Threads `known` does not know are left out, and a line
 * left with none. */
export function flyRows(since: readonly Line[], known: (id: string) => boolean): FlyRow[] {
  const out: FlyRow[] = [];
  const listed = new Set<string>();
  for (const l of since) {
    const ids = l.ids.filter(known);
    if (ids.length > 1) { out.push({ kind: "many", key: l.key, at: l.at, line: l, ids }); continue; }
    const id = ids[0];
    if (id === undefined || listed.has(id)) continue;
    listed.add(id);
    out.push({ kind: "thread", key: `${l.key}:${id}`, at: l.at, id });
  }
  return out;
}

/** What happened while the drawer was collapsed. `to`: the handle a thread
 * went to, null for whichever agent takes it. */
export type News =
  | { kind: "posted"; tid: string }
  | { kind: "sent"; tid: string; to: string | null }
  | { kind: "replied"; tid: string; who: string }
  | { kind: "published"; v: number; who: string; note: string | null };

/** The threads and versions the strip last saw, and the threads ClaxBot had taken (`botView.claimed`). */
export type Seen = { threads: readonly Thread[]; versions: readonly Version[]; claimed?: readonly string[] };

/** ClaxBot's participant handle (`bot/send.svelte.ts` `BOT`). */
const CLAXBOT = "claxbot";

/** Agents by participant handle, as the shell names them (working-model.ts `agentNames`). */
export type Names = ReadonlyMap<string, string>;
const none: Names = new Map();
/** The agent with participant handle `h`, as a person reads it: `@` and its name. */
const handle = (h: string, names: Names) => agentShown(names.get(h) ?? h);
/** Who answers on a thread: the agent that owns it, else the comment's author. */
const replier = (t: Thread, c: Thread["comments"][number], names: Names) =>
  t.owner?.name ? agentLabel(t.owner.name) : t.owner?.handle ? handle(t.owner.handle, names) : agentLabel(c.agent?.name ?? c.author_name);

/** What changed from `before` to `after` that the strip tells of: a thread
 * newly sent (or newly taken by ClaxBot), an agent's new comment on a thread already there, a version
 * newer than every one before. The posts of this view come apart
 * (`ViewState.posted`): a thread new to the strip is someone else's, or one
 * this view posts, and either way not news here. Threads first, in their
 * order, then the newest new version. */
export function news(before: Seen, after: Seen, names: Names = none): News[] {
  const out: News[] = [];
  const was = new Map(before.threads.map(t => [t.id, t]));
  for (const t of after.threads) {
    const b = was.get(t.id);
    if (!b) continue;
    if (t.sent_to_agent && !b.sent_to_agent) out.push({ kind: "sent", tid: t.id, to: t.owner?.handle ?? null });
    else if (after.claimed?.includes(t.id) && !before.claimed?.includes(t.id)) out.push({ kind: "sent", tid: t.id, to: CLAXBOT });
    const known = new Set(b.comments.map(c => c.id));
    const reply = [...t.comments].reverse().find(c => !known.has(c.id) && c.author_kind === "agent");
    if (reply) out.push({ kind: "replied", tid: t.id, who: replier(t, reply, names) });
  }
  const top = before.versions.reduce((n, v) => Math.max(n, v.n), 0);
  const v = after.versions.filter(x => x.n > top).sort((a, b) => b.n - a.n)[0];
  if (v && top > 0) out.push({ kind: "published", v: v.n, who: v.agent ? handle(v.agent, names) : agentName(v.agent_harness), note: v.note ?? null });
  return out;
}

/** The box beside the strip: what it says, the thread its Show opens (null:
 * the drawer, as it is), and whether it offers to send that thread. */
export type Flag = { text: string; tid: string | null; send: boolean };

/** The box for `n`. `num`: a thread's pin number, when it has one; `thread`:
 * the thread, as it is now. A posted thread that is already sent, or that
 * ClaxBot took (`claimed`), says so. */
export function flagOf(n: News, num: (tid: string) => number | undefined, thread: (tid: string) => Thread | undefined, names: Names = none, claimed: readonly string[] = []): Flag {
  const name = (tid: string) => { const k = num(tid); return k === undefined ? "Your comment" : `Comment ${k}`; };
  const to = (h: string | null) => (h ? handle(h, names) : "an agent");
  switch (n.kind) {
    case "posted": {
      const t = thread(n.tid);
      if (claimed.includes(n.tid)) return { text: `${name(n.tid)} posted and sent to ${to(CLAXBOT)}.`, tid: n.tid, send: false };
      return t?.sent_to_agent
        ? { text: `${name(n.tid)} posted and sent to ${to(t.owner?.handle ?? null)}.`, tid: n.tid, send: false }
        : { text: `${name(n.tid)} posted. Not sent to anyone yet.`, tid: n.tid, send: true };
    }
    case "sent": return { text: `${name(n.tid)} sent to ${to(n.to)}.`, tid: n.tid, send: false };
    case "replied": { const k = num(n.tid); return { text: `${n.who} replied on ${k === undefined ? "your comment" : `comment ${k}`}.`, tid: n.tid, send: false }; }
    case "published": return { text: `${n.who} published v${n.v}${n.note ? `: ${n.note}${/[.!?]$/.test(n.note) ? "" : "."}` : "."}`, tid: null, send: false };
  }
}
