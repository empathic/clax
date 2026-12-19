// The read routes the Inspect page composes, each called with the viewer's
// own credentials (the owner's shell sends its token, anyone else's request
// is their cookie's): what a route refuses the viewer, the page does not
// show. `readable` turns a refusal (401, 403, 404) into null, so a part the
// viewer may not read shows nothing and says nothing of what exists. The
// page's first render reads its routes' answers from the daemon's
// bootstrap block where the page has one (`Seeds`), and asks the rest.
import { type Artifact, type Version, getToken } from "../api";
import type { BotRun, RunSummary } from "../bot/api";
import { ApiError, readJson } from "../trouble";
import type { GalleryBoot } from "../view/gallery-boot";
import type { PermissionsView } from "../ui/permissions-model";
import { type Collection, DOCS_PAGE, type Doc, fileUrl } from "./model";

async function auth(): Promise<Record<string, string>> {
  const t = await getToken();
  return t ? { authorization: `Bearer ${t}` } : {};
}

const get = async <T>(path: string): Promise<T> => readJson<T>(await fetch(path, { headers: await auth(), cache: "no-store" }));
const e = encodeURIComponent;

/** `p`'s answer, or null when the route refuses the viewer (401, 403, 404): what they may not read. */
export async function readable<T>(p: Promise<T>): Promise<T | null> {
  try { return await p; } catch (x) {
    if (x instanceof ApiError && [401, 403, 404].includes(x.status)) return null;
    throw x;
  }
}

/** The Inspect page's fields of the daemon's bootstrap block
 * (`crates/clax-server/src/shell/gallery.rs`, `inspect_routes`), each the
 * body of one route the page's first render reads: `artifact` (`GET
 * /api/artifacts/<id>`), and for the view the address names
 * `permissions`, `collections`, `docs` (a collection's first page),
 * `runs` and `run` (`GET /api/bot/runs/<run>`). */
export type SeedName = "artifact" | "permissions" | "collections" | "docs" | "runs" | "run";
const SEEDS: SeedName[] = ["artifact", "permissions", "collections", "docs", "runs", "run"];

/** The block's answers for the page's first render: each taken once, by
 * the view the address named when the page loaded; `drop` forgets the
 * rest once that view shows, so no later view reads them. Only an answer
 * that reads (200) is taken: the block's requests carry the load's
 * cookies, never the shell's token, so a route that refused the load may
 * answer the owner's shell, which asks it again. */
export class Seeds {
  #a = new Map<SeedName, { body: unknown }>();
  constructor(boot: GalleryBoot | null) {
    const b = boot as unknown as Record<string, unknown> | null;
    const status = (b?.status ?? {}) as Record<string, unknown>;
    for (const n of SEEDS) {
      const s = status[n];
      if (s === 200 && b?.[n] != null) this.#a.set(n, { body: b[n] });
    }
  }
  /** The block's answer for `name`, once: `{ body }` when its route
   * answered 200, else undefined (the route is asked). */
  take<T>(name: SeedName): { body: T } | undefined {
    const s = this.#a.get(name);
    this.#a.delete(name);
    return s as { body: T } | undefined;
  }
  /** Forgets every answer not taken. */
  drop(): void { this.#a.clear(); }
}

/** `name`'s answer from `seeds` when it has one, else `ask`'s. */
const seeded = <T>(seeds: Seeds | null, name: SeedName, ask: () => Promise<T | null>): Promise<T | null> => {
  const s = seeds?.take<T>(name);
  return s ? Promise.resolve(s.body) : ask();
};

/** The clax with its versions, `{ artifact, versions }`, from the block when it has them; else null, and the page asks. */
export function seededArtifact(seeds: Seeds | null): { artifact: Artifact; versions: Version[] } | null {
  return seeds?.take<{ artifact: Artifact; versions: Version[] }>("artifact")?.body ?? null;
}

/** What the clax declares and what of it is approved (the Permissions panel's read). */
export const permissions = (id: string, seeds: Seeds | null = null) => seeded(seeds, "permissions", () => readable(get<PermissionsView>(`/api/artifacts/${e(id)}/permissions`)));
/** Its collections of documents, with their counts (the owner's listing). */
export const collections = (id: string, seeds: Seeds | null = null) => seeded(seeds, "collections", () => readable(get<{ collections: Collection[] }>(`/api/artifacts/${e(id)}/docs:collections`)));
/** A page of collection `c`'s documents the viewer may read, after `cursor`; the first page from `seeds` when it has it. */
export const docs = (id: string, c: string, cursor: string | null, seeds: Seeds | null = null) => {
  const q = new URLSearchParams({ collection: c, limit: String(DOCS_PAGE) });
  if (cursor) q.set("cursor", cursor);
  const ask = () => readable(get<{ docs: Doc[]; next_cursor: string | null }>(`/api/artifacts/${e(id)}/docs?${q}`));
  return cursor ? ask() : seeded(seeds, "docs", ask);
};
/** The ClaxBot runs on the clax (`GET /api/bot/runs?artifact=`), newest first. */
export const runs = (id: string, seeds: Seeds | null = null) => seeded(seeds, "runs", () => readable(get<{ runs: RunSummary[] }>(`/api/bot/runs?artifact=${e(id)}`)));
/** The run open, from `seeds` when the block has it; else null, and the run's feed asks. */
export const seededRun = (seeds: Seeds | null): BotRun | null => seeds?.take<BotRun>("run")?.body ?? null;

/** A stored file's bytes as text (as UTF-8, a byte that is none shown as U+FFFD). */
export async function fileText(id: string, version: number, path: string): Promise<string> {
  const res = await fetch(fileUrl(id, version, path), { headers: await auth(), cache: "no-store" });
  if (!res.ok) throw new ApiError(res.status, `the file answered ${res.status}`, null);
  return new TextDecoder("utf-8", { fatal: false }).decode(await res.arrayBuffer());
}

/** An object URL of a stored raster image, its type `type` (one of the
 * page's image types, never the file's own word for it); the caller
 * revokes it. */
export async function imageUrl(id: string, version: number, path: string, type: string): Promise<string> {
  const res = await fetch(fileUrl(id, version, path), { headers: await auth(), cache: "no-store" });
  if (!res.ok) throw new ApiError(res.status, `the file answered ${res.status}`, null);
  return URL.createObjectURL(new Blob([await res.arrayBuffer()], { type }));
}
