// The words the run panel says of a run of a clax's agent (docs/contract.md,
// "Runs of a pack's agent") and of a clax's long-lived state (the Pack API
// reference, section 13): which agent or variant ran, on which model tier,
// the packs it was bound to and those left out, its result, what each of
// its script steps did with the state, and the states' sizes. Every name,
// kind and result here is a pack author's, a variant writer's or the run's
// text: each is shown through `shownText`, as text, never as markup.
import { shownText } from "../caps/shown-text";
import type { AgentRun, StepKept, Tier } from "./api";

/** The prefix of a variant's path (`clax:agents/<name>`). */
const VARIANTS = "clax:agents/";

const quoted = (s: string) => `“${shownText(s)}”`;

/** Which agent ran, in words: "The agent “groomer” of the pack “board”",
 * "The variant “triage-mine”, version 4", or, with no agent named, that
 * Clax cannot say. */
export function agentWords(r: Pick<AgentRun, "agent" | "variant">): string {
  const path = r.variant?.path ?? r.agent;
  if (!path) return "Clax cannot say which agent this run is of.";
  if (path.startsWith(VARIANTS)) {
    const v = r.variant;
    return `The variant ${quoted(path.slice(VARIANTS.length))}${v ? `, version ${v.version}` : ""}`;
  }
  const slash = path.indexOf("/");
  return slash < 0 ? `The agent ${quoted(path)}` : `The agent ${quoted(path.slice(slash + 1))} of the pack ${quoted(path.slice(0, slash))}`;
}

const TIERS: Record<Tier, string> = { quick: "Quick", default: "Default", complex: "Complex" };

/** The model a run used: its tier, when the view names it, and the model itself ("Quick tier · claude-haiku-5-5"). */
export function tierWords(tier: Tier | null | undefined, model: string): string {
  return tier && Object.hasOwn(TIERS, tier) ? `${TIERS[tier]} tier · ${model}` : model;
}

const LEFT_OUT: Record<string, string> = {
  waiting: "it waits for approval",
  withdrawn: "its approval was withdrawn",
  name_taken: "a surface joined to this clax takes its name",
  limit: "the run already had as many packs as a run may",
  unsupported: "this Clax cannot run it",
  tests_failed: "its tests fail on this build of Clax",
  tests_inconclusive: "its tests have not passed on this build of Clax yet",
};
/** A pack left out of the run and why, in words; a reason this shell has no words for is never shown as it is. */
export function leftOutWords(p: { name: string; why: string }): string {
  return `${quoted(p.name)}: ${Object.hasOwn(LEFT_OUT, p.why) ? LEFT_OUT[p.why] : "left out"}`;
}

/** A run's result as the panel shows it: a string as it is, anything else as indented JSON. */
export function resultText(result: unknown): string {
  return shownText(typeof result === "string" ? result : JSON.stringify(result, null, 2) ?? String(result));
}

/** What a script step did with its run's long-lived state, one line each:
 * the parts it began with, read and committed, by name and version. */
export function keptLines(k: StepKept): string[] {
  const list = (refs: { part: string; version: number }[]) => (refs.length ? refs.map(r => `${quoted(r.part)} v${r.version}`).join(", ") : "none");
  return [`Began with: ${list(k.began)}`, `Read: ${list(k.read)}`, `Committed: ${list(k.committed)}`];
}

/** A size in bytes, short ("812 bytes", "1.5 KiB", "2 MiB"). */
export function bytesText(n: number): string {
  if (n < 1024) return `${n} ${n === 1 ? "byte" : "bytes"}`;
  const [v, unit] = n < 1024 * 1024 ? [n / 1024, "KiB"] : [n / (1024 * 1024), "MiB"];
  return `${v.toFixed(1).replace(/\.0$/, "")} ${unit}`;
}

/** What Delete asks before it deletes state `name` of `parts` parts, and what it does to runs on it. */
export function deleteKeptWords(name: string, parts: number): string {
  return `Delete the state ${quoted(name)} and its ${parts} ${parts === 1 ? "part" : "parts"}? Runs started on it are not stopped: they will find its parts gone, and a change they commit to a part they read before is refused. This cannot be undone.`;
}
