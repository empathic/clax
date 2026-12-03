// Approving a clax's packs (docs/contract.md, "Approving packs"; the Pack
// API reference, 9.1): what `GET /api/artifacts/<id>/pack-approvals` says of
// each pack the current version carries, the words the bar, the dialog and
// the Permissions panel use for it, and the two writes. An approval names
// the version and hash the person was shown, so a pack that changed under
// the dialog is refused (409 `stale_version`) and shown again, never
// approved in their name. Everything a pack's files say is its author's
// text: it is shown as text, never as HTML or Markdown.
import { getToken } from "../api";
import { readError, readJson } from "../trouble";
import type { Undecided } from "./pack-files";
import { shortHash } from "./shown-text";

export type { Undecided };
export { shortHash, shownText } from "./shown-text";

/** What a hash of a pack is: `waiting` (no approval), `in_force` (new runs bind it), `serving` (approved, not in force: runs that pinned it may still call it), `withdrawn` (every call refused). */
export type PackState = "waiting" | "in_force" | "serving" | "withdrawn";
/** One operation of the pack's surface, and who answers it: its library (which a thread run may call) or the open page. */
export type PackOperation = { name: string; access: string; waits: boolean; answered_by: "library" | "page" };
/** One approval of the pack, at one hash. */
export type PackApproval = {
  name: string; hash: string; version: number; needs: unknown; deps: { name: string; hash: string }[]; thread_ops: string[]; data: number;
  approved_at: string; by: string; withdrawn_at: string | null; withdrawn_by: string | null;
};
/** What changed since the hash approved last (`since`, null with none): each text cut to 64 KiB by the daemon. */
export type PackChanges = { since: string | null; added: string[]; removed: string[]; changed: { path: string; before: string; after: string }[] };
/** A pack this one's library calls (the Pack API reference, 8.10), at the hash an approval pins (`null` when the version carries none valid), with the operations it may call. */
export type PackDependency = { name: string; hash: string | null; operations: string[] };
/** What this build of Clax knows of the hash's tests (Pack API reference,
 * 9.2): `status` null when they have not run on this build; `accepted`
 * when their undecided result was accepted for this clax ("publish
 * anyway"), by whom; `refused` the code an approval of the hash is refused
 * with on this build, null when it may be approved (only a hash whose
 * tests passed here). */
export type PackTests = {
  build: string; status: "passed" | "failed" | "inconclusive" | null; passed: number | null; total: number | null;
  accepted: { by: string; accepted_at: string; via: string | null } | null;
  refused?: "tests_failed" | "tests_inconclusive" | null;
};
/** One pack the current version carries. Every Clax that carries packs
 * (a local or hosted native daemon, the hosted Worker) fills each member;
 * they are optional for a Clax that answers without them. */
export type PackView = {
  name: string; hash: string; clax_pack: string; data: number; state: PackState; in_force: string | null; approvals: PackApproval[];
  needs?: Record<string, unknown>; operations?: PackOperation[]; thread_default?: string[]; depends_on?: PackDependency[]; texts?: Record<string, string>; changes?: PackChanges;
  tests?: PackTests;
};
/** What this Clax allows a run of any agent: the model tiers it has, and its own limits (a local daemon's read gives it). */
export type PackEnvironment = { tiers: string[]; max_steps: number; max_run_credits: number; max_run_minutes: number };
/** The answer to `GET /api/artifacts/<id>/pack-approvals`. */
export type PackApprovalsView = { version: number; packs: PackView[]; environment?: PackEnvironment };

async function auth(): Promise<Record<string, string>> {
  const token = await getToken();
  return token ? { authorization: `Bearer ${token}` } : {};
}

/** `GET /api/artifacts/<id>/pack-approvals`; rejects with the refusal's `ApiError`. */
export async function loadPackApprovals(id: string): Promise<PackApprovalsView> {
  return readJson<PackApprovalsView>(await fetch(`/api/artifacts/${id}/pack-approvals`, { headers: await auth() }));
}

/** `PUT /api/artifacts/<id>/pack-approvals/<name>` with the version and hash
 * the person was shown and the operations they ticked for thread runs.
 * Rejects with the refusal's `ApiError`; a 409 (`stale_version`) means the
 * pack changed since, so the caller loads it again and shows the change. */
export async function approvePack(id: string, name: string, version: number, hash: string, threadOps: string[]): Promise<void> {
  const res = await fetch(`/api/artifacts/${id}/pack-approvals/${encodeURIComponent(name)}`, {
    method: "PUT",
    headers: { "content-type": "application/json", ...(await auth()) },
    body: JSON.stringify({ version, hash, thread_ops: threadOps }),
  });
  if (!res.ok) throw await readError(res);
}

/** `DELETE /api/artifacts/<id>/pack-approvals/<name>`: withdraws every hash of the pack. */
export async function withdrawPack(id: string, name: string): Promise<void> {
  const res = await fetch(`/api/artifacts/${id}/pack-approvals/${encodeURIComponent(name)}`, { method: "DELETE", headers: await auth() });
  if (!res.ok) throw await readError(res);
}

/** Who took a decision, as the screens say it: `owner` is the clax's owner; anyone else by their ID. */
function who(by: string): string {
  return by === "owner" ? "the owner" : by.startsWith("person:") ? `person ${by.slice("person:".length)}` : by;
}

/** What the dialog says of the hash's tests on this build of Clax, or null
 * when the daemon says nothing of them. */
export function testWords(p: PackView): string | null {
  const t = p.tests;
  if (!t) return null;
  if (t.accepted) {
    const how = t.accepted.via === "fork" ? " (carried from the clax it was forked from)" : t.accepted.via ? " (carried from its draft or app)" : "";
    return `Its tests could not be decided on this machine; it was published anyway by ${who(t.accepted.by)}${how}. It can be approved only once its tests pass; they run again in the background.`;
  }
  switch (t.status) {
    case "passed": return t.total === 0 ? "It has no library tests." : `Its ${t.total} library ${t.total === 1 ? "test passes" : "tests pass"} on this build of Clax.`;
    case "failed": return "Its tests fail on this build of Clax: it cannot be approved, and new ClaxBot runs leave it out until a version whose tests pass is published.";
    case "inconclusive": return "Its tests could not be decided on this machine: it can be approved only once they pass; they run again in the background.";
    default: return "Its tests have not run on this build of Clax yet: it can be approved, and ClaxBot runs bind it, only once they pass; they run in the background now.";
  }
}


const ACCEPT_PATH = /^\/api\/artifacts\/[A-Za-z0-9]+\/pack-tests\/sha256:[0-9a-f]{64}$/;

/** The packs a `tests_inconclusive` refusal's error object offers to
 * publish anyway (each with an `accept` of method `PUT` on this daemon's
 * `/api/artifacts/<id>/pack-tests/<hash>`); none for any other refusal, or
 * one that names no accept route (a new clax). */
export function undecidedOf(error: unknown): Undecided[] {
  const e = error as { code?: unknown; packs?: unknown } | null;
  if (!e || e.code !== "tests_inconclusive" || !Array.isArray(e.packs)) return [];
  const out: Undecided[] = [];
  for (const p of e.packs as { pack?: unknown; hash?: unknown; accept?: { method?: unknown; path?: unknown } }[]) {
    const path = p?.accept?.path;
    if (p?.accept?.method !== "PUT" || typeof path !== "string" || !ACCEPT_PATH.test(path)) continue;
    if (typeof p.pack !== "string" || typeof p.hash !== "string") continue;
    out.push({ pack: p.pack, hash: p.hash, path });
  }
  return out;
}

/** What "publish anyway" asks before it accepts `packs`' undecided tests. */
export function anywayWords(packs: Undecided[]): string {
  const names = packs.map(p => `“${p.pack}”`).join(", ");
  return `The tests of ${packs.length === 1 ? "the pack" : "the packs"} ${names} could not be decided on this machine (they ran out of time or computing power, or no sandbox could run them). Publish anyway? The version is then published, and later versions with the same files are too, but a pack published this way cannot be approved, and its library runs on nothing, until its tests pass on this build.`;
}

/** `PUT` each accept route of `packs`: the person's decision to publish them anyway. Rejects with the first refusal's `ApiError`. */
export async function publishAnyway(packs: Undecided[]): Promise<void> {
  for (const p of packs) {
    const res = await fetch(p.path, { method: "PUT", headers: await auth() });
    if (!res.ok) throw await readError(res);
  }
}

/** The packs of `v` that wait for approval at the hash the current version carries. */
export function waitingPacks(v: PackApprovalsView | null): PackView[] {
  return v?.packs.filter(p => p.state === "waiting") ?? [];
}

const quoted = (names: string[]) => names.map(n => `“${n}”`).join(", ");

/** The bar's text: `v5 asks for: ClaxBot pack “board”`. */
export function packBarText(version: number, waiting: PackView[]): string {
  return `v${version} asks for: ClaxBot ${waiting.length === 1 ? "pack" : "packs"} ${quoted(waiting.map(p => p.name))}`;
}

/** What the state of the hash the current version carries means, in plain words. */
export function stateWords(p: PackView): string {
  switch (p.state) {
    case "waiting":
      return p.in_force
        ? `Waits for your approval. Until then, ClaxBot's runs use the hash approved before (${shortHash(p.in_force)}).`
        : "Waits for your approval. ClaxBot does not use this pack until you approve it.";
    case "in_force": return "In force: new ClaxBot runs on this clax use it.";
    case "serving": return "Approved, not in force: no new run uses it; runs that started on it may still call it until they end.";
    case "withdrawn": return "Withdrawn: ClaxBot's calls to it are refused, in runs already started too.";
  }
}

/** The Permissions panel's short state line for the pack. */
export function stateLabel(p: PackView): string {
  switch (p.state) {
    case "waiting": return "Waiting for approval";
    case "in_force": return "In force";
    case "serving": return "Approved, not in force";
    case "withdrawn": return "Withdrawn: its calls are refused";
  }
}

/** What the Permissions panel asks before it withdraws pack `name`, and what that does to runs in flight. */
export function withdrawWords(name: string): string {
  return `Withdraw every approval of the pack “${name}”? No new ClaxBot run will use it, and runs already started on it are refused at their next call to it. What they did before stays done. You can approve it again later.`;
}

/** The approval of `p` at `hash`, if there is one. */
export function approvalOf(p: PackView, hash: string): PackApproval | null {
  return p.approvals.find(a => a.hash === hash) ?? null;
}

/** The older approved hashes of `p` that still serve runs that started on
 * them: approved, not withdrawn, neither the hash in force nor the one the
 * current version carries. */
export function servingApprovals(p: PackView): PackApproval[] {
  return p.approvals.filter(a => a.withdrawn_at === null && a.hash !== p.in_force && a.hash !== p.hash);
}

/** What `needs` lets the pack's library reach, one line each. */
/** Items as a sentence lists them: "a", "a and b", "a, b and c". */
export function andList(items: string[]): string {
  return items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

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

/** What approving says of the packs the library calls: each at the hash it pins, whose approval the call needs as well. */
export function dependsOnLines(deps: PackDependency[] | undefined): string[] {
  return (deps ?? []).map(d => `Calls “${d.name}” (${d.operations.join(", ")}) at ${d.hash ? shortHash(d.hash) : "no valid hash"}: approving pins that hash, and its calls run only while “${d.name}” is approved at it too.`);
}

/** How an operation's access is said: what calling it may do. */
export function accessWords(op: PackOperation): string {
  const a = op.access === "read" ? "reads" : op.access === "write" ? "writes" : op.access === "effect" ? "acts outside the documents" : op.access;
  return `${a}${op.waits ? ", waits for the viewer" : ""}${op.answered_by === "page" ? ", answered by the open page" : ""}`;
}

/** An agent's own bounds on a run (the Pack API reference, 5.1), each left out when it gives none. */
export type AgentLimits = { max_steps?: number; max_run_credits?: number; max_run_minutes?: number };
/** One agent the pack defines, as its file under `agents/` says: its model tier (`model`, "default" when its file names none; null when the file does not parse), its limits and its words. */
export type PackAgent = { name: string; model: string | null; allow: string[]; limits: AgentLimits; words: string | null };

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

/** The agents `texts` defines (`agents/<name>.json`, with its words inline or the words file it names). A file that does not parse shows as an agent with nothing known; its text is shown with the pack's files. */
export function packAgents(texts: Record<string, string> | undefined): PackAgent[] {
  if (!texts) return [];
  return Object.keys(texts).filter(p => /^agents\/[^/]+\.json$/.test(p)).sort().map(path => {
    const name = path.slice("agents/".length, -".json".length);
    let m: { model?: unknown; allow?: unknown; limits?: unknown; words?: unknown } | null = null;
    try { m = JSON.parse(texts[path]); } catch { /* shown as written below */ }
    if (!m || typeof m !== "object") return { name, model: null, allow: [], limits: {}, words: null };
    const words = m.words as { file?: unknown } | string | undefined;
    const file = typeof words === "object" && words && typeof words.file === "string" ? `agents/${words.file}` : null;
    const given = (m.limits && typeof m.limits === "object" ? m.limits : {}) as Record<string, unknown>;
    const limits: AgentLimits = {};
    for (const k of ["max_steps", "max_run_credits", "max_run_minutes"] as const) if (typeof given[k] === "number") limits[k] = given[k];
    return {
      name,
      model: typeof m.model === "string" ? m.model : "default",
      allow: Array.isArray(m.allow) ? m.allow.map(String) : [],
      limits,
      words: typeof words === "string" ? words : file !== null && Object.hasOwn(texts, file) ? texts[file] : null,
    };
  });
}

/** The pack's files in the order the dialog shows them: the agents' first, then skills, the surface, the library, the manifest and the rest. */
export function fileOrder(paths: string[]): string[] {
  const rank = (p: string) => (p.startsWith("agents/") ? 0 : p.startsWith("skills/") ? 1 : p === "surface.d.ts" ? 2 : p === "lib.js" ? 3 : p === "pack.json" ? 4 : 5);
  return [...paths].sort((a, b) => rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0));
}

/** The thread operations to tick first: the route's default, of the operations the library answers. */
export function defaultTicks(p: PackView): string[] {
  const library = new Set((p.operations ?? []).filter(o => o.answered_by === "library").map(o => o.name));
  return (p.thread_default ?? []).filter(o => library.has(o));
}
