// The read routes the Inspect page composes, each called with the viewer's
// own credentials (the owner's shell sends its token, anyone else's request
// is their cookie's): what a route refuses the viewer, the page does not
// show. `readable` turns a refusal (401, 403, 404) into null, so a part the
// viewer may not read shows nothing and says nothing of what exists.
import { getToken } from "../api";
import type { KeptState } from "../bot/api";
import { ApiError, readJson } from "../trouble";
import type { PermissionsView } from "../ui/permissions-model";
import { type ClaxRun, type Collection, type Doc, fileUrl } from "./model";
import type { PacksView } from "./packs";
import { type CandidateBrief, type CandidateFull, type Check, candidateFileUrl } from "../view/candidates-model";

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

/** What the clax declares and what of it is approved (the Permissions panel's read). */
export const permissions = (id: string) => readable(get<PermissionsView>(`/api/artifacts/${e(id)}/permissions`));
/** Its packs: the current version's, and older ones still used by running runs (`GET …/packs`). */
export const packs = (id: string) => readable(get<PacksView>(`/api/artifacts/${e(id)}/packs`));
/** Its long-lived states, by name, with their parts' names and versions. */
export const kept = (id: string) => readable(get<{ states: KeptState[] }>(`/api/artifacts/${e(id)}/kept`));
/** Its collections of documents, with their counts (the owner's listing). */
export const collections = (id: string) => readable(get<{ collections: Collection[] }>(`/api/artifacts/${e(id)}/docs:collections`));
/** A page of collection `c`'s documents the viewer may read, after `cursor`,
 * as large as the docs route's own default page (`clax_store::docs::DEFAULT_LIMIT`). */
export const docs = (id: string, c: string, cursor: string | null) => {
  const q = new URLSearchParams({ collection: c });
  if (cursor) q.set("cursor", cursor);
  return readable(get<{ docs: Doc[]; next_cursor: string | null }>(`/api/artifacts/${e(id)}/docs?${q}`));
};
/** Every ClaxBot run on the clax the viewer may see, of every kind. */
export const runs = (id: string) => readable(get<{ runs: ClaxRun[] }>(`/api/artifacts/${e(id)}/runs`));

/** The clax's candidates (proposed versions), newest first. */
export const candidates = (id: string) => readable(get<{ candidates: CandidateBrief[] }>(`/api/artifacts/${e(id)}/candidates`));
/** One candidate with its checks and files. */
export const candidate = (id: string, cid: string) => readable(get<{ candidate: CandidateFull }>(`/api/artifacts/${e(id)}/candidates/${e(cid)}`));
/** Version `n`'s checks on new builds. */
export const versionChecks = (id: string, n: number) => readable(get<{ checks: Check[] }>(`/api/artifacts/${e(id)}/versions/${n}/checks`));

/** One of a candidate's files as text. */
export async function candidateFileText(c: Pick<CandidateBrief, "url">, path: string): Promise<string> {
  const res = await fetch(candidateFileUrl(c, path), { headers: await auth(), cache: "no-store" });
  if (!res.ok) throw new ApiError(res.status, `the file answered ${res.status}`, null);
  return new TextDecoder("utf-8", { fatal: false }).decode(await res.arrayBuffer());
}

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
