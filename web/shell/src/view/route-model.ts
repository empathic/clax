// What the page's own composer and the artifact view need of a composer's
// routing, apart from the thread card's (view/card-model.ts), which loads
// with the threads: the route line's shape, a new comment's route, and
// whether an undone resolve must send its thread again.
import type { Thread } from "../threads";
import { ANY_AGENT, type Mention, agentLabel, handleOf } from "./mention-model";

/** One name on the route line: an agent (with its live dot) or a person. */
export type RoutePart = { kind: "agent"; text: string } | { kind: "person"; text: string };
/** The line beside the button: `idle` (nothing typed, nothing held),
 * `none` (typed, no one hears), or `to` and who. `title`: the rule, in full. */
export type Route = { state: "idle" | "none" | "to"; to: RoutePart[]; title: string };

/** The routing rule, in full: the route line's title while no one hears. */
export const RULE = "What you write reaches no one, agents included, unless an @ sends it: @agent for any agent here, or a name.";

/** A new comment's route line and button label, as the daemon routes a new
 * thread's body: agents named get it; else `@agent` sends it to any agent
 * here; people mentioned are told; else no one hears of it. */
export function newComment(text: string, mentions: readonly Mention[]): { route: Route; label: string } {
  const named = [...new Set(mentions.flatMap(m => (m.who.kind === "agent" ? [agentLabel(m.who.name)] : [])))];
  const any = mentions.some(m => m.who.kind === "any");
  const people = [...new Set(mentions.flatMap(m => (m.who.kind === "person" ? [m.who.name] : [])))];
  const agents = named.length ? named : any ? [`${handleOf(ANY_AGENT)} (any agent here)`] : [];
  const to: RoutePart[] = [...agents.map(a => ({ kind: "agent" as const, text: a })), ...people.map(p => ({ kind: "person" as const, text: p }))];
  const label = named.length ? `Post & send to ${named.join(", ")}` : any ? `Post & send to ${handleOf(ANY_AGENT)}` : "Post comment";
  if (!text.trim()) return { route: { state: "idle", to: [], title: RULE }, label };
  return { route: to.length ? { state: "to", to, title: "The @ sends it." } : { state: "none", to: [], title: RULE }, label };
}

/** Whether a resolve dropped a send still waiting to be taken (the daemon
 * deletes a resolved thread's undelivered rows), so an undo sends it again. */
export const waitingSend = (t: Thread): boolean => t.status === "open" && !!t.sent_to_agent && (t.feedback_state?.state === "sent" || t.feedback_state?.state === "withheld");
