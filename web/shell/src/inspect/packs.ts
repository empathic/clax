// A clax's packs as the Inspect page's Declares shows them, read from
// `GET /api/artifacts/<id>/packs` (the Pack API reference): each pack the
// current version carries, and each older version's pack that an unended
// ClaxBot run started with and still uses until it ends. A pack is part of
// the clax's source, as its `lib.js` is: it asks nobody for anything. Pure
// functions over the read: what its tests did on this build and why new
// runs leave it out, what `needs` lets its library reach, its operations,
// its agents and skills (read from its files) and who last wrote each
// agent's words, and its files in the order they are shown. Everything a pack's files say is its author's text: the
// page shows it as text, never as HTML or Markdown.
import { shortHash } from "../caps/shown-text";

/** One operation of the pack's surface, and who answers it: its library or the open page. */
export type PackOperation = { name: string; access: string; waits: boolean; answered_by: "library" | "page" };
/** A pack this one's library calls (the Pack API reference, 8.10), at the hash the current version carries (`null` when it carries none valid), with the operations it may call. */
export type PackDependency = { name: string; hash: string | null; operations: string[] };
/** What this build of Clax knows of the pack's tests (the Pack API
 * reference, 9.2): `status` null when they have not run on this build;
 * `binds` whether new ClaxBot runs bind the
 * pack on this build, and `why` not when they do not. */
export type PackTests = {
  build: string; status: "passed" | "failed" | "inconclusive" | null; passed: number | null; total: number | null;
  binds: boolean; why: "tests_failed" | "tests_inconclusive" | null;
};
/** Who last wrote an agent's words (its agent file, and the words file it
 * names): the version that last changed either, and who published it: a
 * person (with no agent session), a person's agent (through its session), or
 * a ClaxBot run (`run`, its ID). */
export type WordsBy = { version: number; kind: "person" | "agent" | "claxbot"; run?: string };
/** One agent of a current pack as the read names it, with who last wrote its words (`null` when not known). */
export type PackAgentWriter = { name: string; words_by: WordsBy | null };
/** What this Clax allows a run of any agent: the model tiers it has, and its own limits. */
export type PackEnvironment = { tiers: string[]; max_steps: number; max_run_credits: number; max_run_minutes: number };
/** One pack: its name, its hash, the version that carries it, whether that
 * is the current version, and how many unended ClaxBot runs started with
 * this hash. Its tests, needs, operations and dependencies are given for a
 * current pack only; its files (by path from the pack's directory,
 * `cases/` left out) for every pack, empty when Clax no longer has them. */
export type PackEntry = {
  name: string; hash: string; version: number; current: boolean; runs: number;
  clax_pack?: string; data?: number; tests?: PackTests; needs?: Record<string, unknown>;
  operations?: PackOperation[]; depends_on?: PackDependency[]; files?: Record<string, string>;
  agents?: PackAgentWriter[];
};
/** The answer to `GET /api/artifacts/<id>/packs`: the current packs first, by name, then older ones still used by running runs. */
export type PacksView = { version: number; environment?: PackEnvironment; packs: PackEntry[] };

/** Items as a sentence lists them: "a", "a and b", "a, b and c". */
export function andList(items: string[]): string {
  return items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

/** Whether the pack is the current version's, or how many running runs still use it. */
export function useWords(p: Pick<PackEntry, "current" | "runs">): string {
  if (p.current) return "Current";
  return `Still used by ${p.runs} running ${p.runs === 1 ? "run" : "runs"}`;
}

/** What the pack's cases did on this build of Clax, or null when the read says nothing of them. */
export function testWords(t: PackTests | undefined): string | null {
  if (!t) return null;
  switch (t.status) {
    case "passed": return t.total === 0 ? "It has no library tests." : `Its ${t.total} library ${t.total === 1 ? "test passes" : "tests pass"} on this build of Clax.`;
    case "failed": return `Its tests fail on this build of Clax${t.total ? ` (${t.passed ?? 0} of ${t.total} pass)` : ""}.`;
    case "inconclusive": return "Its tests could not be decided on this machine and are not run again on this build: new ClaxBot runs leave it out until its cases are fixed and it is published again.";
    default: return "Its tests have not run on this build of Clax yet; they run in the background now.";
  }
}

/** Why new ClaxBot runs leave the pack out on this build, or null when they bind it. */
export function bindWords(t: PackTests | undefined): string | null {
  if (!t || t.binds) return null;
  return t.why === "tests_failed"
    ? "New ClaxBot runs leave it out: its tests failed here."
    : "New ClaxBot runs leave it out: its tests are not yet decided here.";
}

/** What `needs` lets the pack's library reach, one line each. */
export function needsLines(needs: Record<string, unknown> | undefined): string[] {
  if (!needs) return [];
  const lines: string[] = [];
  const list = (v: unknown) => (Array.isArray(v) ? andList(v.map(String)) : JSON.stringify(v));
  const collections = (v: unknown[]) => `${v.length === 1 ? "collection" : "collections"} ${list(v)}`;
  const db = needs.db as Record<string, unknown> | undefined;
  if (db && typeof db === "object") {
    if (Array.isArray(db.read) && db.read.length) lines.push(`Reads the ${collections(db.read)}`);
    if (Array.isArray(db.write) && db.write.length) lines.push(`Writes the ${collections(db.write)}`);
  }
  const packs = needs.packs as Record<string, unknown> | undefined;
  if (packs && typeof packs === "object") for (const [name, ops] of Object.entries(packs)) lines.push(`Calls the pack “${name}”: ${list(ops)}`);
  for (const [k, v] of Object.entries(needs)) if (k !== "db" && k !== "packs") lines.push(`${k}: ${JSON.stringify(v)}`);
  if (!lines.length) lines.push("Reaches no documents and calls no other pack: it only computes.");
  return lines;
}

/** The packs the library calls, each at the hash the current version carries. */
export function dependsOnLines(deps: PackDependency[] | undefined): string[] {
  return (deps ?? []).map(d => `Calls “${d.name}” (${d.operations.join(", ")}) at ${d.hash ? shortHash(d.hash) : "no valid hash"}`);
}

/** How an operation's access is said: what calling it may do. */
export function accessWords(op: PackOperation): string {
  const a = op.access === "read" ? "reads" : op.access === "write" ? "writes" : op.access === "effect" ? "acts outside the documents" : op.access;
  return `${a}${op.waits ? ", waits for the viewer" : ""}${op.answered_by === "page" ? ", answered by the open page" : ""}`;
}

/** An agent's own bounds on a run (the Pack API reference, 5.1), each left out when it gives none. */
export type AgentLimits = { max_steps?: number; max_run_credits?: number; max_run_minutes?: number };
/** One agent the pack defines, as its file under `agents/` says: its model tier (`model`, "default" when its file names none; null when the file does not parse), the operations it may call, its limits, its words, and the lowest db level that may start it (`start`, "owner" when its file names none; null when the file does not parse). */
export type PackAgent = { name: string; model: string | null; allow: string[]; limits: AgentLimits; words: string | null; start: string | null };
/** One skill the pack defines, as its file under `skills/` says: its description, the operations it is about, and its text (null when the file does not parse, or names a text file the pack lacks). */
export type PackSkill = { name: string; description: string | null; about: string[]; text: string | null };

/** A count as the shell writes one: with separators ("1,200"). */
const count = new Intl.NumberFormat("en-US");

/** What an agent's limits let one run of it spend: "at most 6 steps, 50 credits and 10 minutes a run"; with none of its own, that this Clax's apply. */
export function limitWords(l: AgentLimits): string {
  const n = (v: number | undefined, one: string) => (v === undefined ? null : `${count.format(v)} ${one}${v === 1 ? "" : "s"}`);
  const parts = [n(l.max_steps, "step"), n(l.max_run_credits, "credit"), n(l.max_run_minutes, "minute")].filter((p): p is string => p !== null);
  return parts.length ? `at most ${andList(parts)} a run` : "no limits of its own: this Clax's apply";
}

/** What of agent `a` this Clax refuses at a run's start (`invalid_settings`), each said: a tier it has no model for, and each limit above its own. None without the environment, or for an agent whose file does not parse. */
export function refusedWords(a: PackAgent, env: PackEnvironment | null | undefined): string[] {
  if (!env || a.model === null) return [];
  const out: string[] = [];
  if (!env.tiers.includes(a.model)) out.push(`This Clax has no tier “${a.model}”: a run of it is refused.`);
  const units = { max_steps: "step", max_run_credits: "credit", max_run_minutes: "minute" } as const;
  for (const k of ["max_steps", "max_run_credits", "max_run_minutes"] as const) {
    const v = a.limits[k];
    if (v !== undefined && v > env[k]) out.push(`${count.format(v)} ${units[k]}s is above this Clax's ${count.format(env[k])}: a run of it is refused.`);
  }
  return out;
}

/** Who last wrote the words of `agent` of `p`, as the read says it; null for an older pack or one the read says nothing of. */
export function wordsByOf(p: Pick<PackEntry, "agents">, agent: string): WordsBy | null {
  return p.agents?.find(a => a.name === agent)?.words_by ?? null;
}

/** Who last wrote an agent's words, as Declares says it beside the agent: a
 * ClaxBot run's words are said to be no person's; null when not known. */
export function wordsByWords(w: WordsBy | null | undefined): string | null {
  if (!w) return null;
  switch (w.kind) {
    case "claxbot": return `Its words were last written by a ClaxBot run${w.run ? ` (${w.run})` : ""} in v${w.version}, not published by a person.`;
    case "agent": return `Its words were last written in v${w.version}, published by a person's agent.`;
    case "person": return `Its words were last written in v${w.version}, published by a person.`;
  }
  return null;
}

/** A definition file's JSON object, or null when it does not parse to one. */
function parsed(text: string): Record<string, unknown> | null {
  try {
    const v: unknown = JSON.parse(text);
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : null;
  } catch { return null; }
}

/** A text given inline or as `{"file": …}` beside its definition in `dir`. */
function textOf(v: unknown, dir: string, files: Record<string, string>): string | null {
  if (typeof v === "string") return v;
  const file = v && typeof v === "object" && typeof (v as { file?: unknown }).file === "string" ? `${dir}/${(v as { file: string }).file}` : null;
  return file !== null && Object.hasOwn(files, file) ? files[file] : null;
}

/** The definitions directly under `dir` (`agents/<name>.json`), by name. */
const defs = (files: Record<string, string>, dir: string) =>
  Object.keys(files).filter(p => new RegExp(`^${dir}/[^/]+\\.json$`).test(p)).sort().map(path => ({ path, name: path.slice(dir.length + 1, -".json".length) }));

/** The agents `files` defines (`agents/<name>.json`, with its words inline or the words file it names). A file that does not parse shows as an agent with nothing known; its text is shown with the pack's files. */
export function packAgents(files: Record<string, string> | undefined): PackAgent[] {
  if (!files) return [];
  return defs(files, "agents").map(({ path, name }) => {
    const m = parsed(files[path]);
    if (!m) return { name, model: null, allow: [], limits: {}, words: null, start: null };
    const given = (m.limits && typeof m.limits === "object" ? m.limits : {}) as Record<string, unknown>;
    const limits: AgentLimits = {};
    for (const k of ["max_steps", "max_run_credits", "max_run_minutes"] as const) if (typeof given[k] === "number") limits[k] = given[k];
    return {
      name,
      model: typeof m.model === "string" ? m.model : "default",
      allow: Array.isArray(m.allow) ? m.allow.map(String) : [],
      limits,
      words: textOf(m.words, "agents", files),
      start: typeof m.start === "string" ? m.start : "owner",
    };
  });
}

/** The skills `files` defines (`skills/<name>.json`, with its text inline or the text file it names). A file that does not parse shows as a skill with nothing known. */
export function packSkills(files: Record<string, string> | undefined): PackSkill[] {
  if (!files) return [];
  return defs(files, "skills").map(({ path, name }) => {
    const m = parsed(files[path]);
    if (!m) return { name, description: null, about: [], text: null };
    return {
      name,
      description: typeof m.description === "string" ? m.description : null,
      about: Array.isArray(m.about) ? m.about.map(String) : [],
      text: textOf(m.text, "skills", files),
    };
  });
}

/** The pack's files in the order they are shown: the agents' first, then skills, the surface, the library, the manifest and the rest. */
export function fileOrder(paths: string[]): string[] {
  const rank = (p: string) => (p.startsWith("agents/") ? 0 : p.startsWith("skills/") ? 1 : p === "surface.d.ts" ? 2 : p === "lib.js" ? 3 : p === "pack.json" ? 4 : 5);
  return [...paths].sort((a, b) => rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0));
}
