// The operations of a pack library's `clax` (the Pack API reference,
// section 8.5), in the format of Clax's own surface file: what the
// library host checks each inner call's arguments against (8.5, check
// 1). Below these comment lines it is the reference's declaration
// without `clax.error`, which is a function of the prelude and no
// operation; a test holds the two equal, and the four reads equal to
// those of crates/clax-bot/src/clax.d.ts.
declare const clax: {
  db: {
    /** The artifact's document collections. @read @throws forbidden */
    collections(): Promise<string[]>;
    /** A page of a collection's documents. @read @throws forbidden @throws not_found @throws invalid */
    list(collection: string, opts?: { limit?: Int; cursor?: string }): Promise<DocPage>;
    /** One document, or null. @read @throws forbidden @throws invalid */
    get(collection: string, id: string): Promise<Doc | null>;
    /** Every document matching a query (field equality: {field: value}), however many pages they take; `too_large` past the store's bound on an unlimited query. @read @throws forbidden @throws invalid @throws too_large */
    query(collection: string, q: Record<string, unknown>): Promise<Doc[]>;
    /** Writes up to 50 documents at once: all land or none do. Each update and delete pins `if_version`, and so does a set of a document this call read. A library makes at most one batch a call. @write @throws forbidden @throws conflict @throws not_found @throws too_large @throws quota_exceeded @throws invalid @throws one_write */
    batch(writes: DocWrite[]): Promise<DocRef[]>;
  };
};
interface Doc {
  id: string;
  version: Int;
  data: unknown;
}
interface DocPage {
  docs: Doc[];
  next_cursor?: string | null;
}
interface DocWrite {
  op: "set" | "update" | "delete";
  collection: string;
  id: string;
  /** set: the whole document; update: the fields to merge; delete: left out. */
  data?: Record<string, unknown>;
  if_version?: Int;
}
interface DocRef {
  id: string;
  version: Int;
}
