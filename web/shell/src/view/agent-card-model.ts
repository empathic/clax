// An agent's card (the small popover any place the shell names an agent
// opens): pure functions over the artifact's agents, the agents at work and
// the threads. A field the daemon does not send (an older daemon, another
// Clax's relayed agent, another person's agent's branch) is null, and the
// card shows nothing for it.
import type { Thread } from "../threads";
import { type AgentView, type Working, clock, harnessLabel, newestFirst, whose } from "./working-model";

/** A thread the card links to: its ID, its number in the list (absent when unnumbered). */
export type CardThread = { id: string; n: number | null };
export type AgentCard = {
  handle: string;
  /** The agent's name as the shell shows it, without the `@`. */
  name: string;
  /** "Your agent", "Sam's agent", or whose Clax it relays from; null when unknown. */
  whose: string | null;
  /** The harness as a product name ("Claude Code"); null when unknown. */
  harness: string | null;
  /** Its session's branch; only ever sent for the viewer's own agents. */
  branch: string | null;
  /** How long its session has been live ("42 min"); null when unknown or ended. */
  session: string | null;
  /** Whether a send can reach it now. */
  here: boolean;
  /** What it works on now: the threads (numbered first), its message, the elapsed clock. */
  working: { threads: CardThread[]; message: string | null; elapsed: string } | null;
  /** The open threads it owns here, in list order. */
  owned: CardThread[];
};

/** The handle of the agent `key` names: a handle, else a shown name or an
 * agent name (an `@` before it and case are ignored). Null when none does. */
export function resolveAgent(key: string, agents: AgentView[], names: Map<string, string>, working: Working[] = []): string | null {
  if (agents.some(a => a.handle === key) || working.some(w => w.agent === key)) return key;
  const k = key.replace(/^@/, "").toLowerCase();
  for (const [handle, name] of names) if (name.toLowerCase() === k) return handle;
  return agents.find(a => a.name?.toLowerCase() === k)?.handle ?? working.find(w => w.name?.toLowerCase() === k)?.agent ?? null;
}

/** How long a session that started at `since` has been live, coarsely:
 * "just now", "12 min", "3 h", "2 h 5 min" under ten hours, "4 d". */
export function sessionAge(since: string, now: Date): string | null {
  const t = new Date(since).getTime();
  if (Number.isNaN(t)) return null;
  const m = Math.max(0, Math.floor((now.getTime() - t) / 60_000));
  if (m < 1) return "just now";
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  if (h < 10) return m % 60 ? `${h} h ${m % 60} min` : `${h} h`;
  if (h < 48) return `${h} h`;
  return `${Math.floor(h / 24)} d`;
}

const byNumber = (ids: string[], numbers: Map<string, number>): CardThread[] =>
  ids.map(id => ({ id, n: numbers.get(id) ?? null })).sort((a, b) => (a.n ?? Infinity) - (b.n ?? Infinity));

export type CardInput = {
  handle: string; agents: AgentView[]; names: Map<string, string>; working: Working[]; threads: Thread[];
  numbers: Map<string, number>; me: string | null; now: Date;
};

/** The card of agent `handle`; null when the artifact knows no such agent. */
export function agentCard(i: CardInput): AgentCard | null {
  const a = i.agents.find(x => x.handle === i.handle);
  const w = newestFirst(i.working).find(x => x.agent === i.handle);
  if (!a && !w) return null;
  const name = i.names.get(i.handle) ?? a?.name ?? w?.name ?? a?.harness ?? w?.harness ?? "agent";
  const p = a?.person;
  // Another person's agent is named with them; the viewer's own (or, for a
  // viewer unknown, the owner's) is "Your agent", as the people panel reads.
  const theirs = !!p && p.public_id !== i.me && (!!i.me || !p.owner);
  const who = a?.via ? `Via ${a.via}` : p ? (theirs ? `${whose(p.name)} agent` : "Your agent") : null;
  const harness = a?.harness ?? w?.harness;
  const here = !!a?.live || !!w;
  const owned = i.threads.filter(t => t.status === "open" && t.owner && (t.owner.handle ? t.owner.handle === i.handle : !!t.owner.name && t.owner.name === (a?.name ?? w?.name))).map(t => t.id);
  return {
    handle: i.handle,
    name,
    whose: who ? who.charAt(0).toUpperCase() + who.slice(1) : null,
    harness: harness ? harnessLabel(harness) : null,
    branch: a?.branch || null,
    session: here && a?.started_at ? sessionAge(a.started_at, i.now) : null,
    here,
    working: w ? { threads: byNumber(w.thread_ids, i.numbers), message: w.message, elapsed: clock(w.started_at, i.now) } : null,
    owned: byNumber(owned, i.numbers),
  };
}
