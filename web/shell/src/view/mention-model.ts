// @mentions in what a person types, read as the daemon reads them
// (crates/clax-core/src/mentions.rs, crates/clax-server/src/routes/threads.rs
// `mentions_agent`), so what the composer promises is what happens:
// - `@agent` sends the thread on: to its owner agent while that agent is
//   live, else to every live agent on the artifact (its owner and
//   watchers), the first of which to take it becomes its owner;
// - `@name`, a live agent's name in any case, sends it to that agent,
//   whether or not it is on the artifact yet, when it may read it
//   (`resolve_named`; `GET /api/agents?artifact=` lists those agents);
// - `@Display Name`, a person's whole display name, records a mention of
//   them (their inbox), and sends nothing to an agent.
// An agent is written as its handle, `@` and its name, everywhere the card
// names it: the text a person reads is the text that sends to it.
import type { ListedAgent, Participants } from "../api";
import { type AgentView, harnessLabel } from "./working-model";

/** The word `@agent` is, as typed. */
export const ANY_AGENT = "agent";

/** Who an `@` can name: an agent by its name (`name`, typed after the `@`),
 * or a person by their display name. `detail` is the line the @ menu shows. */
export type Mentionable =
  | { kind: "any"; name: typeof ANY_AGENT; detail: string }
  | { kind: "agent"; name: string; handle: string; detail: string; live: boolean; elsewhere?: boolean }
  | { kind: "person"; name: string; publicId: string; detail: string };

/** One mention in a text: `[start, end)` covers the `@` and the name. */
export type Mention = { start: number; end: number; who: Mentionable };

/** An agent's name as written: `@claude`. */
export const handleOf = (name: string): string => `@${name}`;

/** Whether `s` has an agent name's form (M22, `clax_core::names::is_valid`, any case). */
export const isAgentName = (s: string): boolean => /^[a-z0-9][a-z0-9._-]{0,31}$/i.test(s);

/** An agent named as its handle when its name has a name's form, else as given (a harness label). */
export const agentLabel = (name: string): string => (isAgentName(name) ? handleOf(name) : name);

const alnum = (c: string | undefined) => !!c && /[\p{L}\p{N}]/u.test(c);
const word = (c: string | undefined) => alnum(c) || c === "_" || c === "-";
const nameChar = (c: string | undefined) => !!c && /[A-Za-z0-9._-]/.test(c);
/** What may follow a person's name for it to be a mention (`mentioned`). */
const personEnd = (c: string | undefined) => c === undefined || /\s/.test(c) || ".,;:!?)]}'\"".includes(c);

/** The mentions in `text` of `who`, in order, never overlapping. An agent's
 * name wins over a person's of the same spelling; both route as the daemon
 * routes them, so only the first is drawn. */
export function findMentions(text: string, who: readonly Mentionable[]): Mention[] {
  const out: Mention[] = [];
  const agents = who.filter(w => w.kind === "agent");
  const people = who.filter(w => w.kind === "person").sort((a, b) => b.name.length - a.name.length);
  const any = who.find(w => w.kind === "any");
  const lower = text.toLowerCase();
  for (let i = text.indexOf("@"); i >= 0; i = text.indexOf("@", i + 1)) {
    if (out.length && i < out[out.length - 1].end) continue;
    const before = text[i - 1];
    let len = 0;
    while (nameChar(text[i + 1 + len])) len++;
    const run = text.slice(i + 1, i + 1 + len);
    const bare = run.replace(/\.+$/, "");
    if (!alnum(before)) {
      // `@agent`, in lower case only: not after a word character or a full stop (`mentions_agent`, which matches it case-sensitively).
      if (any && before !== "_" && before !== "-" && before !== "." && bare === ANY_AGENT && !word(text[i + 1 + bare.length + (bare.length < run.length ? 1 : 0)])) {
        out.push({ start: i, end: i + 1 + bare.length, who: any });
        continue;
      }
      const a = agents.find(x => x.name.toLowerCase() === run.toLowerCase()) ?? (bare.length < run.length ? agents.find(x => x.name.toLowerCase() === bare.toLowerCase()) : undefined);
      if (a) {
        out.push({ start: i, end: i + 1 + a.name.length, who: a });
        continue;
      }
      const p = people.find(x => lower.startsWith(x.name.toLowerCase(), i + 1) && personEnd(text[i + 1 + x.name.length]));
      if (p) out.push({ start: i, end: i + 1 + p.name.length, who: p });
    }
  }
  return out;
}

/** `text` cut into plain runs and mentions, for drawing it highlighted. */
export type Segment = { text: string; mention: Mentionable | null };
export function segments(text: string, who: readonly Mentionable[]): Segment[] {
  const out: Segment[] = [];
  let at = 0;
  for (const m of findMentions(text, who)) {
    if (m.start > at) out.push({ text: text.slice(at, m.start), mention: null });
    out.push({ text: text.slice(m.start, m.end), mention: m.who });
    at = m.end;
  }
  if (at < text.length) out.push({ text: text.slice(at), mention: null });
  return out;
}

/** The `@` being typed at `caret`: where it is and what follows it so far;
 * null when the caret is not in one. */
export function mentionQuery(text: string, caret: number): { at: number; query: string } | null {
  const m = /(^|[^\p{L}\p{N}])@([A-Za-z0-9._-]*)$/u.exec(text.slice(0, caret));
  return m ? { at: caret - m[2].length - 1, query: m[2] } : null;
}

/** The options for `query`: those whose name, or a word of it, starts with
 * it, in `who`'s order (`@agent`, then agents, then people). */
export function mentionOptions(who: readonly Mentionable[], query: string): Mentionable[] {
  const q = query.toLowerCase();
  return who.filter(w => !q || w.name.toLowerCase().startsWith(q) || w.name.toLowerCase().split(/[\s._-]+/).some(p => p.startsWith(q)));
}

/** `text` with the `@` at `at` (typed up to `caret`) completed to `who`,
 * and a space after it; and where the caret goes. */
export function insertMention(text: string, at: number, caret: number, who: Mentionable): { text: string; caret: number } {
  const ins = `@${who.name} `;
  const rest = text.slice(caret).replace(/^[A-Za-z0-9._-]*/, "");
  return { text: text.slice(0, at) + ins + rest.replace(/^ /, ""), caret: at + ins.length };
}

/** Who can be mentioned on an artifact: `@agent`, then each live agent with
 * a name on it, this viewer's first (as the daemon lists them), then the
 * live agents not on it that an `@` still reaches (`reach`, from `GET
 * /api/agents?artifact=`: the daemon sends to them and gives them a watch),
 * marked `elsewhere`, this viewer's first (`owner`: the viewer is the
 * owner, whose agents the daemon lists without a person), then the people with a display
 * name other than this viewer. ClaxBot (`builtin`) is not here: an `@` does
 * not reach it; the Send menu does. `mine` tells this viewer's agents
 * (`sendsFor`'s rule); `working`, the handles at work now. */
export function mentionables(agents: readonly AgentView[], people: Participants["people"] = [], opts: { me?: string | null; working?: ReadonlySet<string>; reach?: readonly ListedAgent[] | null; owner?: boolean } = {}): Mentionable[] {
  const any: Mentionable = { kind: "any", name: ANY_AGENT, detail: "Any agent on this clax: the first one free takes it" };
  const live = agents.filter(a => a.live && !a.builtin && a.name && isAgentName(a.name));
  const own = (a: AgentView) => !a.person || (opts.me === undefined ? !!a.person.owner : a.person.public_id === opts.me);
  const ag: Mentionable[] = [...live.filter(own), ...live.filter(a => !own(a))].map(a => ({
    kind: "agent", name: a.name!, handle: a.handle, live: true,
    detail: [own(a) ? "Your agent" : `${a.person?.name ?? "Another person"}'s agent`, a.via ? `via ${a.via}` : harnessLabel(a.harness), opts.working?.has(a.handle) ? "working" : "idle"].join(" · "),
  }));
  // An agent the daemon lists without a person is the owner's (this
  // viewer's when `owner`); with one, that person's.
  const here = new Set(live.map(a => a.name!.toLowerCase()));
  const away = (opts.reach ?? []).filter(a => a.live && !a.builtin && a.name && isAgentName(a.name) && !here.has(a.name.toLowerCase()));
  const ownL = (a: ListedAgent) => (a.person === null ? !!opts.owner : !!opts.me && a.person === opts.me);
  const whose = (a: ListedAgent) => (ownL(a) ? "Your agent" : `${people.find(p => p.public_id === a.person)?.display_name?.trim() || (a.person === null ? "The owner" : "Another person")}'s agent`);
  const listed = new Set<string>();
  for (const a of [...away.filter(ownL), ...away.filter(x => !ownL(x))]) {
    if (listed.has(a.name!.toLowerCase())) continue;
    listed.add(a.name!.toLowerCase());
    ag.push({ kind: "agent", name: a.name!, handle: a.handle ?? a.name!, live: true, elsewhere: true, detail: [whose(a), a.harness ? harnessLabel(a.harness) : null, "not on this artifact"].filter(Boolean).join(" · ") });
  }
  const seen = new Set<string>();
  const ps: Mentionable[] = [];
  for (const p of people) {
    const n = p.display_name?.trim();
    if (!n || p.public_id === opts.me || n.toLowerCase() === ANY_AGENT || seen.has(n.toLowerCase())) continue;
    seen.add(n.toLowerCase());
    ps.push({ kind: "person", name: n, publicId: p.public_id, detail: "Gets it in their inbox" });
  }
  return [any, ...ag, ...ps];
}
