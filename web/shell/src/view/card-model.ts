// A thread card's composer: what its one primary button does and says, and
// the quiet line beside it that says who will hear of what is typed (the
// daemon's routing: view/mention-model.ts). Typed text reaches no one,
// agents included, unless an `@` or the button's menu sends it; a reply on
// a thread an agent holds goes to that agent.
import type { Thread } from "../threads";
import { ANY_AGENT, type Mention, agentLabel, handleOf } from "./mention-model";
import { RULE, type Route, type RoutePart } from "./route-model";

export type { Route, RoutePart } from "./route-model";

/** Where a Send goes: any agent (`@agent`, the daemon's untargeted send),
 * one agent by handle, or no one. `fallback`: the caller's own Send target
 * (the sidebar's remembered or default agent), sent with no `to`. */
export type Dest =
  | { kind: "any"; fallback?: boolean; label?: string }
  | { kind: "agent"; handle: string; name: string; fallback?: boolean; plain?: boolean }
  | { kind: "none" };

/** A destination as the button and the line write it: an agent as its handle, Clax's own (`plain`, ClaxBot) by its name. */
export const destLabel = (d: Exclude<Dest, { kind: "none" }>): string => (d.kind === "any" ? handleOf(d.label ?? ANY_AGENT) : d.plain ? d.name : agentLabel(d.name));

/** The thread's owner agent while it is live: the one a reply on it reaches. */
export const heldBy = (t: Thread): { name: string; handle?: string } | null =>
  t.owner?.live && t.owner.name ? { name: t.owner.name, handle: t.owner.handle } : null;

/** Sent, and no agent is running to take it: it can be sent on. */
export const stranded = (t: Thread): boolean => t.status === "open" && !!t.sent_to_agent && t.feedback_state?.state === "agent_ended";

/** Whether the card offers a Send: an open thread not yet sent, or one stranded. */
export const sendable = (t: Thread): boolean => t.status === "open" && (!t.sent_to_agent || stranded(t));

export type CardInput = {
  t: Thread;
  /** The box's text. */
  text: string;
  /** The mentions in it (`findMentions`). */
  mentions: readonly Mention[];
  /** The menu's choice for this card; undefined while none was made. */
  chosen?: Dest;
  /** The Send the card makes with an empty box and no choice; null when
   * none is ready (only other people's agents are live: the button opens
   * the menu). */
  fallback: Dest | null;
  /** The viewer may send here. */
  canSend: boolean;
};

/** The primary button: its label, whether it is off, and what it does:
 * post the text (`post`), then send (`send`), or open the menu (`pick`). */
export type Primary = { label: string; disabled: boolean; post: boolean; send: Dest | null; pick: boolean };

/** The first `@agent` or agent mention in the text: where the reply goes on the daemon's own reading. */
const mentionedAgent = (ms: readonly Mention[]): Exclude<Dest, { kind: "none" }> | null => {
  for (const m of ms) {
    if (m.who.kind === "any") return { kind: "any" };
    if (m.who.kind === "agent") return { kind: "agent", handle: m.who.handle, name: m.who.name };
  }
  return null;
};

export function primary({ t, text, mentions, chosen, fallback, canSend }: CardInput): Primary {
  const typed = !!text.trim();
  const m = mentionedAgent(mentions);
  if (sendable(t) && canSend) {
    // An `@` sends it with the reply (the daemon routes the comment), so the
    // card sends nothing more; otherwise the menu's choice, and with an
    // empty box the caller's own target.
    if (m) return { label: `${typed ? "Reply & send" : "Send"} to ${destLabel(m)}`, disabled: !typed, post: typed, send: null, pick: false };
    const d = chosen ?? (typed ? null : fallback);
    if (d && d.kind !== "none") return { label: `${typed ? "Reply & send" : "Send"} to ${destLabel(d)}`, disabled: false, post: typed, send: d, pick: false };
    if (!typed && !d && chosen === undefined && fallback === null) return { label: "Send to …", disabled: false, post: false, send: null, pick: true };
    return { label: "Reply", disabled: !typed, post: typed, send: null, pick: false };
  }
  // A reply naming another agent goes to it, not to the thread's holder.
  // `@agent` on a thread a live agent holds reaches that agent, as any reply does.
  const held = heldBy(t);
  const same = !!held && (m?.kind === "any" || (m?.kind === "agent" && m.name.toLowerCase() === held.name.toLowerCase()));
  if (m && typed && !same) return { label: `Reply & send to ${destLabel(m)}`, disabled: false, post: true, send: null, pick: false };
  return { label: "Reply", disabled: !typed, post: typed, send: null, pick: false };
}


/** Who hears of the reply as typed, as the daemon routes it: agents named
 * get it (not the thread's holder); else `@agent`, which reaches the holder
 * while it is live and any agent here otherwise; else a sent thread's agents
 * get every reply; else what the button sends to. People mentioned are told. */
export function route({ t, text, mentions, chosen }: Pick<CardInput, "t" | "text" | "mentions" | "chosen">): Route {
  const typed = !!text.trim();
  const held = heldBy(t);
  const named = mentions.flatMap(m => (m.who.kind === "agent" ? [m.who.name] : []));
  const any = mentions.some(m => m.who.kind === "any");
  const people = [...new Set(mentions.flatMap(m => (m.who.kind === "person" ? [m.who.name] : [])))];
  const agents: string[] = [];
  const anyone = `${handleOf(ANY_AGENT)} (any agent here)`;
  if (named.length) agents.push(...new Set(named.map(agentLabel)));
  else if (any) agents.push(held ? agentLabel(held.name) : anyone);
  else if (t.sent_to_agent && !stranded(t)) agents.push(held ? agentLabel(held.name) : anyone);
  else if (typed && chosen && chosen.kind !== "none" && sendable(t)) agents.push(chosen.kind === "any" ? anyone : destLabel(chosen));
  const to: RoutePart[] = [...agents.map(a => ({ kind: "agent" as const, text: a })), ...people.map(p => ({ kind: "person" as const, text: p }))];
  if (!typed && !(t.sent_to_agent && !stranded(t))) return { state: "idle", to: [], title: RULE };
  if (to.length) return { state: "to", to, title: named.length || any ? "The @ sends it." : t.sent_to_agent ? "The agent that holds a thread gets every reply on it." : "The button sends it." };
  return { state: "none", to: [], title: RULE };
}

/** The card's line about a send still waiting to be taken, naming where it went. */
export function sentLine(t: Thread): string | null {
  if (t.status !== "open" || !t.sent_to_agent || t.feedback_state?.state !== "sent") return null;
  return t.owner?.name ? `Sent to ${agentLabel(t.owner.name)}, waiting for it to pick this up` : `Sent to ${handleOf(ANY_AGENT)}: the first agent free takes it`;
}


/** How a thread's replies show: all of them, or the first comment, a fold
 * of `hidden` earlier replies, and the last `tail`. Folds only past `max`. */
export function foldReplies(count: number, open: boolean, max = 4, tail = 2): { head: number; hidden: number; tail: number } | null {
  if (open || count <= max) return null;
  return { head: 1, hidden: count - 1 - tail, tail };
}
