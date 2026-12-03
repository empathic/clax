// A site's document routes in memory, as a pack's library reaches them
// from the page (origin-client.ts `db.lib_*`, `pack.describe`), for the
// bridge's tests: `fetch` answers `/_clax/api/docs…`, `docs:batch` and
// `docs:collections` as the owner's site does (clax-store's app_data:
// each document's version from one sequence, `max(seq, current) + 1`; a
// batch all or nothing, without last-writer-wins: a pin that differs, or a
// pin on a missing document, is a 409 `conflict`, a write without a pin of
// a document that exists a 400 `if_version_required`, each naming the
// entry), and `packs/<name>` from `describe`.
import { vi } from "vitest";

type Stored = { data: Record<string, unknown>; version: number };
type Seed = Record<string, Record<string, Record<string, unknown>>>;

const json = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const error = (status: number, code: string, message: string, extra: Record<string, unknown> = {}) => json({ error: { code, message, ...extra } }, status);
const equal = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const DELETE_MARKER = "__delete__";
const isMarker =(v: unknown) => typeof v === "object" && v !== null && !Array.isArray(v) && Object.keys(v).length === 1 && (v as Record<string, unknown>)[DELETE_MARKER] === true;

function merge(base: Record<string, unknown>, patch: Record<string, unknown>) {
  for (const [k, v] of Object.entries(patch)) {
    if (isMarker(v)) delete base[k];
    else if (typeof base[k] === "object" && base[k] !== null && !Array.isArray(base[k]) && typeof v === "object" && v !== null && !Array.isArray(v)) merge(base[k] as Record<string, unknown>, v as Record<string, unknown>);
    else base[k] = v;
  }
}

export class FakeSite {
  readonly docs = new Map<string, Stored>();
  seq = 0;
  /** Every request, `METHOD path?query`. */
  readonly requests: string[] = [];
  /** `describe`: the pack descriptor for a name and version, or null. */
  describe: (name: string, version: number) => unknown = () => null;
  /** When set, the answer to the next request instead of the site's. */
  next: (() => Response | Promise<Response>) | null = null;
  /** Runs before each request is answered, with its method and path:
   * another writer's change lands then. */
  onRequest: (method: string, path: string, body: unknown) => void = () => {};

  constructor(seed: Seed = {}) {
    for (const [c, ds] of Object.entries(seed)) for (const [id, data] of Object.entries(ds)) this.docs.set(`${c}/${id}`, { data: structuredClone(data), version: 1 });
    if (this.docs.size) this.seq = 1;
  }

  /** Every document, by collection and ID, as a case's `after` writes them. */
  dump(): Seed {
    const out: Seed = {};
    for (const [path, d] of [...this.docs].sort(([a], [b]) => (a < b ? -1 : 1))) {
      const at = path.lastIndexOf("/");
      (out[path.slice(0, at)] ??= {})[path.slice(at + 1)] = d.data;
    }
    return out;
  }

  /** Installs this site as `fetch`. */
  install(): void {
    vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit = {}) => {
      const u = new URL(url);
      const method = init.method ?? "GET";
      this.requests.push(`${method} ${u.pathname}${u.search}`);
      const body = typeof init.body === "string" ? JSON.parse(init.body) : null;
      this.onRequest(method, u.pathname, body);
      if (this.next) {
        const n = this.next;
        this.next = null;
        return n();
      }
      return this.answer(method, u, body);
    }));
  }

  private doc(path: string) {
    const d = this.docs.get(path)!;
    const at = path.lastIndexOf("/");
    return { path, collection: path.slice(0, at), id: path.slice(at + 1), data: d.data, version: d.version, updated_at: "1970-01-01T00:00:00Z" };
  }

  private answer(method: string, u: URL, body: { writes?: { op: string; path: string; data?: Record<string, unknown>; if_version?: number }[] } | null): Response {
    const rest = u.pathname.replace(/^\/_clax\/api\//, "");
    if (rest.startsWith("packs/")) {
      const d = this.describe(decodeURIComponent(rest.slice("packs/".length)), Number(u.searchParams.get("version")));
      return d ? json(d) : error(404, "not_found", "not found");
    }
    if (rest === "docs:collections") return json({ collections: [...new Set([...this.docs.keys()].map(p => p.slice(0, p.lastIndexOf("/"))))].sort() });
    if (rest.startsWith("docs/")) {
      const path = rest.slice("docs/".length).split("/").map(decodeURIComponent).join("/");
      return this.docs.has(path) ? json({ doc: this.doc(path) }) : error(404, "not_found", "not found", { path });
    }
    if (rest === "docs" && method === "GET") {
      const c = u.searchParams.get("collection")!;
      const limit = Number(u.searchParams.get("limit") ?? 100);
      if (!(limit >= 1 && limit <= 1000)) return error(400, "invalid_argument", "limit is 1 to 1000");
      const where = JSON.parse(u.searchParams.get("where") ?? "[]") as [string, string, unknown][];
      const cursor = u.searchParams.get("cursor");
      const all = [...this.docs.keys()].filter(p => p.slice(0, p.lastIndexOf("/")) === c).sort()
        .filter(p => !cursor || p > `${c}/${cursor}`)
        .filter(p => where.every(([k, , v]) => equal(this.docs.get(p)!.data[k], v)));
      const page = all.slice(0, limit);
      return json({ docs: page.map(p => this.doc(p)), next_cursor: all.length > limit ? page[page.length - 1].slice(c.length + 1) : null });
    }
    if (rest === "docs:batch" && method === "POST" && body?.writes) return this.batch(body.writes);
    return error(404, "not_found", "no such route");
  }

  private batch(writes: { op: string; path: string; data?: Record<string, unknown>; if_version?: number }[]): Response {
    const docs = new Map(this.docs);
    let seq = this.seq;
    const results: unknown[] = [];
    for (const [i, w] of writes.entries()) {
      const cur = docs.get(w.path);
      const at = { op: i, path: w.path };
      const pin = w.if_version ?? null;
      if (cur && pin !== null && cur.version !== pin) return error(409, "conflict", `batch write ${i} (${w.path}): document ${w.path} is at version ${cur.version}`, { ...at, current: cur.version });
      if (!cur && pin !== null) return error(409, "conflict", `batch write ${i} (${w.path}): document ${w.path} does not exist`, { ...at, current: null });
      if (cur && pin === null) return error(400, "if_version_required", `batch write ${i} (${w.path}): document ${w.path} exists at version ${cur.version}`, { ...at, current: cur.version });
      if (w.op === "update" && !cur) return error(404, "not_found", `batch write ${i} (${w.path}): not found`, at);
      seq = Math.max(seq, cur?.version ?? 0) + 1;
      if (w.op === "delete") {
        docs.delete(w.path);
        results.push({ op: "delete", path: w.path, version: null, deleted: true });
        continue;
      }
      const data = w.op === "set" ? structuredClone(w.data!) : structuredClone(cur!.data);
      if (w.op === "update") merge(data, structuredClone(w.data!));
      docs.set(w.path, { data, version: seq });
      results.push({ op: w.op, path: w.path, version: seq, deleted: false });
    }
    this.docs.clear();
    for (const [k, v] of docs) this.docs.set(k, v);
    this.seq = seq;
    return json({ results });
  }
}
