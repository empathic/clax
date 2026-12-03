// The rules a pack's library runs under in the page, as the server's
// library runtime applies them to a run's call (crates/clax-pack-run's
// host.rs; the Pack API reference, 3.2, 8.5 and 8.6): `needs` (which
// collections a library reaches), the pinning of a batch's entries to the
// versions the call read, and the store's own checks of a batch that need
// no store (clax-store's `batch_writes` and `check_batch`, clax-core's
// `check_body`). Pure functions; pack/run.ts applies them in the host's
// order. In the page they are checks on the library's author, not walls:
// the page's own `db` reaches the same collections (8.11). Agreement with
// the Rust runtime is held by the conformance fixture
// (crates/clax-pack-run/conformance/page), whose `constants.json` holds
// the numbers below (web/bridge/test/pack-conformance.test.ts).

/** `clax_store::docs::MAX_BATCH`. */
export const MAX_BATCH = 50;
/** `clax_core::db::MAX_DOC_BYTES`. */
export const MAX_DOC_BYTES = 256 * 1024;
/** `clax_core::db::MAX_DOC_DEPTH`. */
export const MAX_DOC_DEPTH = 32;
/** `clax_core::db::MAX_PATH_BYTES`. */
export const MAX_PATH_BYTES = 1000;
/** `clax_core::db::MAX_SEGMENTS`. */
export const MAX_SEGMENTS = 16;
/** `clax_core::db::MAX_SEGMENT_BYTES`. */
export const MAX_SEGMENT_BYTES = 200;

/** A refusal of an inner call: its code (the library's vocabulary,
 * pack-api 8.5) and message, and for a batch entry its index and path. */
export type Refusal = { code: string; message: string; index?: number; path?: string };

/** A batch entry as a library writes it (pack-api 8.5 `DocWrite`). */
export type Entry = { op: string; collection: string; id: string; data?: unknown; if_version?: number };

const utf8 = (s: string) => new TextEncoder().encode(s).length;

/** Whether `collection` is private to each viewer: at or below one of
 * `selfPrefixes` (`data/users` and each `{self}` rule's prefix, as the
 * site's pack descriptor lists them). `clax_pack::collection::private`. */
export function isPrivate(collection: string, selfPrefixes: readonly string[]): boolean {
  const segs = collection.split("/");
  return selfPrefixes.some(p => {
    const prefix = p.split("/");
    return segs.length >= prefix.length && prefix.every((s, i) => segs[i] === s);
  });
}

/** Whether `pattern` covers `collection`: as many segments, each `*` or
 * equal. `CollectionPattern::matches`. */
export function matches(pattern: string, collection: string): boolean {
  const p = pattern.split("/");
  const c = collection.split("/");
  return p.length === c.length && p.every((s, i) => s === "*" || s === c[i]);
}

/** Whether one of `patterns` covers `collection` for a library, which
 * never reaches a viewer's private documents. `clax_pack::covered`. */
export function covered(patterns: readonly string[], collection: string, selfPrefixes: readonly string[]): boolean {
  return !isPrivate(collection, selfPrefixes) && patterns.some(p => matches(p, collection));
}

/** The collection of the document at `path`: what precedes its last `/`
 * (an ID that holds `/` names a collection below). */
export const collectionOf = (path: string) => {
  const at = path.lastIndexOf("/");
  return at < 0 ? "" : path.slice(0, at);
};

/** Why `collection` is outside a pack's needs, as the host says it. */
export function outside(pack: string, collection: string, side: "read" | "write", selfPrefixes: readonly string[]): string {
  return isPrivate(collection, selfPrefixes)
    ? `the collection \`${collection}\` is private to each viewer (under \`data/users\` or a \`{self}\` rule of the clax), and no pack reaches it`
    : `the collection \`${collection}\` is outside the pack's needs: no pattern of \`${pack}\`'s needs.db.${side} covers it`;
}

/** Why entry `w` on the document at `path` breaks the pinning rule (8.6)
 * given `reads` (each path this call read, with the version of its last
 * read; `null` read and found absent), or `null`. `LibraryHost::pin_refusal`. */
export function pinRefusal(reads: ReadonlyMap<string, number | null>, w: Entry, path: string): string | null {
  const pin = typeof w.if_version === "number" ? w.if_version : null;
  const set = w.op === "set";
  if (!reads.has(path)) {
    if (set) return pin === null ? null : "this call did not read it: a set of a document the call did not read carries no if_version, and creates it";
    return pin === null ? `${w.op === "update" ? "an update" : "a delete"} pins if_version to the version read; read the document first` : null;
  }
  const v = reads.get(path)!;
  if (v !== null) return pin === v ? null : `this call read it at version ${v}; pin if_version to ${v}`;
  if (set) return pin === null ? null : "this call read it and found no document: a set of it carries no if_version";
  return `this call read it and found no document: there is no version to ${w.op}`;
}

/** Whether `seg` is a segment of a document path. `clax_core::db::segment_ok`. */
export function segmentOk(seg: string): boolean {
  return seg !== "" && seg !== "." && seg !== ".." && seg.length <= MAX_SEGMENT_BYTES && /^[A-Za-z0-9_\-.~:@+]+$/.test(seg);
}

/** Why `path` is no document path, or `null`. `clax_core::db::doc_path`. */
export function docPathRefusal(path: string): string | null {
  const segs = path.split("/");
  if (utf8(path) > MAX_PATH_BYTES || segs.length > MAX_SEGMENTS || !segs.every(segmentOk)) return `'${path}' is not a document path`;
  if (segs.length % 2 !== 0) return `'${path}' has ${segs.length} segments; a document path has an even number`;
  return null;
}

/** `clax_core::db::DELETE_MARKER`: `{"__delete__": true}` removes a field in an update. */
const DELETE_MARKER = "__delete__";
const isDeleteMarker =(v: unknown) => typeof v === "object" && v !== null && !Array.isArray(v) && Object.keys(v).length === 1 && (v as Record<string, unknown>)[DELETE_MARKER] === true;

/** Why `data` is no body the store takes, or `null`: an object, at most
 * `MAX_DOC_DEPTH` deep, delete markers only in an update and never in an
 * array, then at most `MAX_DOC_BYTES` as JSON (`too_large`).
 * `clax_core::db::check_body`. */
export function bodyRefusal(data: unknown, allowMarkers: boolean): Refusal | null {
  const invalid = (message: string): Refusal => ({ code: "invalid", message });
  const walk = (v: unknown, depth: number, inArray: boolean): string | null => {
    if (depth > MAX_DOC_DEPTH) return `a document is at most ${MAX_DOC_DEPTH} levels deep`;
    if (isDeleteMarker(v)) return allowMarkers && !inArray ? null : "{\"__delete__\": true} removes a field only in an update, and never inside an array";
    if (Array.isArray(v)) {
      for (const x of v) { const r = walk(x, depth + 1, true); if (r) return r; }
    } else if (typeof v === "object" && v !== null) {
      for (const x of Object.values(v)) { const r = walk(x, depth + 1, false); if (r) return r; }
    }
    return null;
  };
  if (typeof data !== "object" || data === null || Array.isArray(data)) return invalid("a document body is a JSON object");
  if (isDeleteMarker(data)) return invalid("{\"__delete__\": true} as the whole body would remove every field; use delete to remove the document");
  const why = walk(data, 1, false);
  if (why) return invalid(why);
  if (utf8(JSON.stringify(data)) > MAX_DOC_BYTES) return { code: "too_large", message: `a document is at most ${MAX_DOC_BYTES} bytes as JSON` };
  return null;
}

/** The refusal of a batch's entries the store would refuse before writing
 * anything, or `null`: an entry's op and data (`batch_writes`), then the
 * batch's size, each path, each document once and each body
 * (`check_batch`), naming the entry where there is one. */
export function batchRefusal(entries: readonly Entry[]): Refusal | null {
  const paths = entries.map(w => `${w.collection}/${w.id}`);
  const at = (i: number, r: Refusal): Refusal => ({ ...r, message: `batch write ${i} (${paths[i]}): ${r.message}`, index: i, path: paths[i] });
  for (const [i, w] of entries.entries()) {
    const hasData = w.data !== undefined && w.data !== null;
    if (w.op === "set" || w.op === "update") {
      if (!hasData) return at(i, { code: "invalid", message: "a set or an update carries data" });
    } else if (w.op === "delete") {
      if (hasData) return at(i, { code: "invalid", message: "a delete carries no data" });
    } else return at(i, { code: "invalid", message: `op is set, update or delete, not ${JSON.stringify(w.op)}` });
    if (typeof w.if_version !== "number" && w.op !== "set") return at(i, { code: "invalid", message: "an update or a delete pins if_version to the version you read" });
  }
  if (entries.length === 0 || entries.length > MAX_BATCH) return { code: "invalid", message: `a batch holds 1 to ${MAX_BATCH} writes` };
  for (const [i, p] of paths.entries()) {
    const why = docPathRefusal(p);
    if (why) return at(i, { code: "invalid", message: why });
  }
  const seen = new Set<string>();
  for (const [i, w] of entries.entries()) {
    if (seen.has(paths[i])) return at(i, { code: "invalid", message: `a batch addresses each document at most once; '${paths[i]}' appears twice` });
    seen.add(paths[i]);
    if (w.op !== "delete") {
      const r = bodyRefusal(w.data, w.op === "update");
      if (r) return at(i, r);
    }
  }
  return null;
}
