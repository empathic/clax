// The Inspect page's model (`/inspect/<id>`): what a clax is, what it
// holds and what it has done, as pure functions over what the daemon's
// read routes answer. The page's address (`parseInspect`, `inspectHref`);
// a version's files as a tree, and how each is shown (`fileTree`,
// `showAs`, `numbered`), and what became of each between two versions
// (`changeOf`, `comparedFiles`); the capabilities the clax declares
// (`capabilityLines`; its packs are `packs.ts`'s); and its runs, one row
// each (`runRows`).
// Everything a stored file, a pack or a run says is its author's text: the
// page shows it as text, never as markup.
import type { FileMeta } from "../api";
import type { RunSummary } from "../bot/api";
import { bytesText } from "../bot/agent-run";
import { credits, runStatus } from "../bot/model";
import type { PermissionsView } from "../ui/permissions-model";
import { relativeTime } from "../format";

export { bytesText };

/** The page's parts. */
export type Tab = "files" | "checks" | "declares" | "data" | "runs";
export const TABS: { id: Tab; label: string }[] = [
  { id: "files", label: "Files" },
  { id: "checks", label: "Checks" },
  { id: "declares", label: "Declares" },
  { id: "data", label: "Data" },
  { id: "runs", label: "Runs" },
];

/** What the page's address names: the clax, the part shown, and within it
 * the version (null: the current version), the version it is compared
 * with (null: none) and the file, the run, or the collection open. */
export type InspectRoute = { id: string; tab: Tab; version: number | null; compare: number | null; file: string | null; run: string | null; collection: string | null; candidate: string | null };

const ID = /^[0-9a-hj-km-np-tv-z]{12}$/;
const isTab = (t: string | null): t is Tab => TABS.some(x => x.id === t);

const versionOf = (v: string | null) => (v && /^[1-9]\d{0,8}$/.test(v) ? Number(v) : null);

/** The route `/inspect/<id>?tab=…&v=…&cmp=…&file=…&run=…&c=…` names, or null for a path that is none. */
export function parseInspect(pathname: string, search: string): InspectRoute | null {
  const m = /^\/inspect\/([^/]+)\/?$/.exec(pathname);
  if (!m || !ID.test(m[1])) return null;
  const q = new URLSearchParams(search);
  const tab = q.get("tab");
  return {
    id: m[1],
    tab: isTab(tab) ? tab : "files",
    version: versionOf(q.get("v")),
    compare: versionOf(q.get("cmp")),
    file: q.get("file") || null,
    run: q.get("run") || null,
    collection: q.get("c") || null,
    candidate: q.get("cand") || null,
  };
}

/** The address of `r`, leaving out what is its default. */
export function inspectHref(r: Pick<InspectRoute, "id"> & Partial<InspectRoute>): string {
  const q = new URLSearchParams();
  if (r.tab && r.tab !== "files") q.set("tab", r.tab);
  if (r.version) q.set("v", String(r.version));
  if (r.compare) q.set("cmp", String(r.compare));
  if (r.file) q.set("file", r.file);
  if (r.run) q.set("run", r.run);
  if (r.collection) q.set("c", r.collection);
  if (r.candidate) q.set("cand", r.candidate);
  const s = q.toString();
  return `/inspect/${encodeURIComponent(r.id)}${s ? `?${s}` : ""}`;
}

// ---- files ----

/** One entry of a version's file tree: a directory with its entries, or a file with its metadata. */
export type FileNode =
  | { kind: "dir"; name: string; path: string; children: FileNode[] }
  | { kind: "file"; name: string; path: string; meta: FileMeta };

/** The files of a version as a tree: at each level its directories first,
 * then its files, each by name; `index.html` and `clax.json` lead the top
 * level's files. */
export function fileTree(files: Record<string, FileMeta>): FileNode[] {
  type Dir = { kind: "dir"; name: string; path: string; children: FileNode[] };
  const root: Dir = { kind: "dir", name: "", path: "", children: [] };
  for (const path of Object.keys(files)) {
    const segs = path.split("/");
    let at = root;
    for (let i = 0; i < segs.length - 1; i++) {
      const p = segs.slice(0, i + 1).join("/");
      let d = at.children.find((c): c is Dir => c.kind === "dir" && c.path === p);
      if (!d) { d = { kind: "dir", name: segs[i], path: p, children: [] }; at.children.push(d); }
      at = d;
    }
    at.children.push({ kind: "file", name: segs[segs.length - 1], path, meta: files[path] });
  }
  const lead = (n: FileNode) => (n.path === "index.html" ? 0 : n.path === "clax.json" ? 1 : 2);
  const order = (list: FileNode[]): FileNode[] =>
    list
      .map(n => (n.kind === "dir" ? { ...n, children: order(n.children) } : n))
      .sort((a, b) => (a.kind === b.kind ? 0 : a.kind === "dir" ? -1 : 1) || lead(a) - lead(b) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return order(root.children);
}

/** How many files a tree holds. */
export function fileCount(nodes: FileNode[]): number {
  return nodes.reduce((n, x) => n + (x.kind === "file" ? 1 : fileCount(x.children)), 0);
}

/** The largest text the page shows as text: the largest file a version
 * holds, which is the most the file route returns of one
 * (`clax_core::publish::MAX_FILE_BYTES`, 16 MiB). A larger file, such as an
 * asset, shows its size and type. */
export const TEXT_MAX = 16 * 1024 * 1024;
/** Images the page shows as images: raster formats, which an `<img>` draws
 * and never runs. SVG is shown as its source, like any other text. */
export const IMAGE_TYPES: ReadonlySet<string> = new Set(["image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "image/bmp", "image/x-icon", "image/vnd.microsoft.icon"]);
const TEXT_TYPES = /^(text\/|application\/(json|ld\+json|javascript|ecmascript|xml|xhtml\+xml|toml|yaml|x-yaml|x-sh|sql|graphql|manifest\+json|x-typescript|typescript)\b|image\/svg\+xml\b)/;
const TEXT_EXT = /\.(html?|css|m?js|cjs|ts|json|md|txt|svg|xml|toml|ya?ml|csv|tsv|sh|py|rs|sql|map|webmanifest)$/i;

/** How the page shows a file: as `text` (with line numbers), as an `image`,
 * or as `binary` (its size and type alone, `note` saying why). */
export type ShowAs = { as: "text" | "image" | "binary"; note: string | null };

/** How a file of `meta` at `path` is shown. */
export function showAs(path: string, meta: FileMeta): ShowAs {
  const type = meta.content_type.split(";")[0].trim().toLowerCase();
  if (IMAGE_TYPES.has(type)) return { as: "image", note: null };
  if (TEXT_TYPES.test(type) || TEXT_EXT.test(path)) {
    return meta.size > TEXT_MAX ? { as: "binary", note: `Too large to show here (over ${bytesText(TEXT_MAX)}).` } : { as: "text", note: null };
  }
  return { as: "binary", note: "Not text or an image this page shows." };
}

/** `text` as numbered lines, from 1; a final newline ends the last line rather than starting another. */
export function numbered(text: string): { n: number; text: string }[] {
  const lines = text.split(/\r\n|\n|\r/);
  if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
  return lines.map((t, i) => ({ n: i + 1, text: t }));
}

/** What became of a file from one version (`before`) to another (`after`):
 * `added`, `removed`, `changed`, `same`, or `unknown` when both have it
 * with the same size and no hash to tell them apart. */
export type Change = "added" | "removed" | "changed" | "same" | "unknown";

/** What became of the file whose metadata is `before` in one version and `after` in another (undefined where it is absent). */
export function changeOf(before: FileMeta | undefined, after: FileMeta | undefined): Change {
  if (!before) return after ? "added" : "same";
  if (!after) return "removed";
  if (before.sha256 && after.sha256) return before.sha256 === after.sha256 ? "same" : "changed";
  return before.size !== after.size ? "changed" : "unknown";
}

/** What became of a file from a proposed version's base (`before`) to
 * the proposed version (`after`), as `changeOf` says; but while `withheld`
 * of its files are withheld from the reader, a base file it does not list
 * is `withheld`: it may have been changed, or removed. */
export function candidateChangeOf(before: FileMeta | undefined, after: FileMeta | undefined, withheld: number): Change | "withheld" {
  return before && !after && withheld > 0 ? "withheld" : changeOf(before, after);
}

/** The files a comparison lists: those of the version shown (`after`), and
 * those only the version it is compared with (`before`) has, which it
 * shows as removed. */
export function comparedFiles(after: Record<string, FileMeta>, before: Record<string, FileMeta>): Record<string, FileMeta> {
  const out = { ...after };
  for (const [p, m] of Object.entries(before)) if (!Object.hasOwn(out, p)) out[p] = m;
  return out;
}

/** The route that reads a file's stored bytes. */
export function fileUrl(id: string, version: number, path: string): string {
  return `/api/artifacts/${encodeURIComponent(id)}/versions/${version}/files/${path.split("/").map(encodeURIComponent).join("/")}`;
}

// ---- what it declares ----

/** One capability the version in force declares, and whether it is in force or waits. */
export type CapabilityLine = { name: string; state: string };

/** Each capability `p` declares, by name: in force, waiting for approval, or declared and not in force. */
export function capabilityLines(p: Pick<PermissionsView, "declared" | "in_force" | "pending">): CapabilityLine[] {
  const waiting = new Set(p.pending?.capabilities ?? []);
  return Object.keys(p.declared).sort().map(name => ({
    name,
    state: waiting.has(name) ? "Waiting for approval" : Object.hasOwn(p.in_force, name) ? "In force" : "Declared, not in force",
  }));
}

// ---- runs ----

/** What started a run (`GET /api/artifacts/<id>/runs`). */
export type Origin = "thread" | "brief" | "agent" | "page" | "eval" | "other";
/** A run as `GET /api/artifacts/<id>/runs` lists it. */
export type ClaxRun = RunSummary & { origin: Origin; agent: string | null; eval: string | null };

const ORIGINS: Record<Origin, string> = { thread: "Thread", brief: "Brief", agent: "Agent", page: "Page", eval: "Eval", other: "Host" };

/** One row of the runs list. */
export type RunRow = { id: string; kind: string; agent: string | null; who: string; ended: string; cost: string; when: string; at: string };

/** Who a run acts for, as a row names them. */
export function whoOf(r: Pick<RunSummary, "acting_for">): string {
  const a = r.acting_for;
  if (!a) return "Someone";
  return a.name ?? (a.id === "*owner" ? "The owner" : a.id);
}

/** The runs newest first, one row each: kind, agent, who, how it ended (or that it still runs), what it cost and when it started. */
export function runRows(runs: ClaxRun[], now: Date): RunRow[] {
  return [...runs]
    .sort((a, b) => (a.started_at < b.started_at ? 1 : a.started_at > b.started_at ? -1 : a.id < b.id ? 1 : -1))
    .map(r => ({
      id: r.id,
      kind: ORIGINS[r.origin] ?? "Host",
      agent: r.agent,
      who: whoOf(r),
      ended: runStatus(r),
      cost: `${credits(r.credits_milli)} credits`,
      when: relativeTime(r.started_at, now),
      at: r.started_at,
    }));
}

// ---- data ----

/** A document as `GET /api/artifacts/<id>/docs` lists it. */
export type Doc = { path: string; id: string; data: unknown; version: number; updated_at?: string };
/** A collection as `GET /api/artifacts/<id>/docs:collections` lists it. */
export type Collection = { path: string; count: number };

/** A document's data as indented JSON text. */
export function docText(data: unknown): string {
  try { return JSON.stringify(data, null, 2) ?? "null"; } catch { return String(data); }
}
