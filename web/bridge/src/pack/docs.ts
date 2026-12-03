// What a pack's library reads and writes in the page (pack/run.ts): the
// site's document routes as the viewer, through the page's own site client
// (origin-client.ts `send`, so a page the Clax app serves sends its
// batch by the shell as its `db` writes go), answered as a library's
// `clax.db` answers (the Pack API reference, 8.5). In the `pack` part, so a
// page that uses `db` without packs loads none of it.
import { type ApiError, type OriginClient } from "../caps/origin-client";
import { CapabilityError } from "../rpc";
import type { Entry } from "./rules";

/** The most documents a page of a library's `db.query` asks for
 * (`clax_store::docs::MAX_LIMIT`), and the most bytes of the documents'
 * JSON it answers (`MAX_UNLIMITED_QUERY_BYTES`). */
export const MAX_QUERY_PAGE = 1000;
export const MAX_UNLIMITED_QUERY_BYTES = 32 * 1024 * 1024;

type ApiDoc = { id: string; version: number; data: unknown };
type Page = { docs: ApiDoc[]; next_cursor?: string | null };

/** A pack library's inner call refused or failed by the site, in the
 * library's codes (8.5, 8.8; what `clax_store::docs::script_failure` gives
 * a run): `conflict` (also a set of a document another writer created
 * first, `if_version_required`), `not_found` (also a write the clax's rules
 * refuse the viewer), `forbidden`, `invalid`, `too_large` and
 * `quota_exceeded`, each with the batch entry's `op` (its index) and `path`
 * when the site names one. No answer, a 5xx, a refused session, a
 * spectator's write or a rate limit is a failure, not a refusal:
 * `unavailable`, `retryable`, and `landed` when the request may have been
 * written (no answer, or a 5xx). */
export function libraryError(status: number, err: ApiError & { op?: unknown; path?: unknown }): CapabilityError {
  const message = err.message ?? (status ? `HTTP ${status}` : "the site could not be reached");
  const entry = typeof err.op === "number" ? { op: err.op, path: err.path } : {};
  const refusal = (code: string) => new CapabilityError(code, message, entry);
  if (status === 0 || status >= 500) return new CapabilityError("unavailable", message, { retryable: true, landed: true });
  if (status === 401 || status === 429 || err.code === "spectator") return new CapabilityError("unavailable", message, { retryable: true, landed: false });
  switch (err.code) {
    case "conflict": case "if_version_required": return refusal("conflict");
    case "quota_exceeded": return refusal("quota_exceeded");
    case "resource_exhausted": return refusal("too_large");
  }
  if (status === 404) return refusal("not_found");
  if (status === 413) return refusal("too_large");
  if (status === 403) return refusal("forbidden");
  return refusal("invalid");
}

const doc = (d: ApiDoc) => ({ id: d.id, version: d.version, data: d.data });
const utf8 = (s: string) => new TextEncoder().encode(s).length;

/** The documents a library reaches, over the site client `client`. */
export function libraryDocs(client: Pick<OriginClient, "send">) {
  const get = (path: string, missing?: unknown) => client.send(path, {}, libraryError, missing);
  return {
    async collections(): Promise<string[]> {
      return ((await get("docs:collections")) as { collections: string[] }).collections;
    },
    async get(collection: string, id: string) {
      const segs = `${collection}/${id}`.split("/");
      if (segs.some(s => s === "" || s === "." || s === "..")) throw libraryError(400, { message: `'${segs.join("/")}' is not a document path` });
      const r = (await get(`docs/${segs.map(encodeURIComponent).join("/")}`, null)) as { doc: ApiDoc } | null;
      return r ? doc(r.doc) : null;
    },
    async list(collection: string, opts: { limit?: unknown; cursor?: unknown } | null) {
      const q = new URLSearchParams({ collection });
      if (typeof opts?.limit === "number") q.set("limit", String(opts.limit));
      if (typeof opts?.cursor === "string") q.set("cursor", opts.cursor);
      const page = (await get(`docs?${q}`)) as Page;
      return { docs: page.docs.map(doc), next_cursor: page.next_cursor ?? null };
    },
    /** Every match, page by page, under the store's bound on a query
     * without a limit, counted as the documents' JSON. */
    async query(collection: string, match: Record<string, unknown> | null) {
      const where = Object.entries(match ?? {}).map(([k, v]) => [k, "==", v]);
      const q = new URLSearchParams({ collection, limit: String(MAX_QUERY_PAGE) });
      if (where.length) q.set("where", JSON.stringify(where));
      const out: unknown[] = [];
      let bytes = 0;
      let cursor: string | null | undefined = null;
      do {
        if (cursor) q.set("cursor", cursor);
        const page = (await get(`docs?${q}`)) as Page;
        for (const d of page.docs) {
          bytes += utf8(JSON.stringify(d.data));
          if (bytes > MAX_UNLIMITED_QUERY_BYTES) throw new CapabilityError("too_large", `clax.db.query: the documents matching hold more than the ${MAX_UNLIMITED_QUERY_BYTES} bytes a query answers; narrow the query, or read the collection page by page with db.list`);
          out.push(doc(d));
        }
        cursor = page.next_cursor;
      } while (cursor);
      return out;
    },
    /** One batch, without last-writer-wins: an entry without `if_version`
     * creates its document, and the site refuses it where the document
     * exists. A delete's version is the one it deleted: its pin. */
    async batch(entries: Entry[]) {
      const writes = entries.map(w => ({ op: w.op, path: `${w.collection}/${w.id}`, ...(w.data === undefined ? {} : { data: w.data }), ...(typeof w.if_version === "number" ? { if_version: w.if_version } : {}) }));
      const { results } = (await client.send("docs:batch", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ writes }) }, libraryError)) as { results: { version?: number | null }[] };
      return results.map((r, i) => ({ id: writes[i].path.slice(writes[i].path.lastIndexOf("/") + 1), version: r.version ?? writes[i].if_version ?? null }));
    },
  };
}

export type LibraryDocs = ReturnType<typeof libraryDocs>;

/** The pack `name` of version `version` as the site describes it, or null
 * where it has none (a 404); a failure rejects. */
export function describePack(client: Pick<OriginClient, "send">, name: string, version: number): Promise<unknown> {
  const fail = (status: number, err: ApiError) => new CapabilityError("unavailable", err.message ?? (status ? `HTTP ${status}` : "the site could not be reached"));
  return client.send(`packs/${encodeURIComponent(name)}?version=${version}`, {}, fail, null);
}
