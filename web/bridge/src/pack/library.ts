// The declaration of a library's `clax` (the Pack API reference, 8.5;
// crates/clax-pack-run/src/library.d.ts) in the manifest notation, without
// its words: what the page's runtime checks each inner call's arguments
// against, as the server's library host does. The conformance fixture's
// `constants.json` holds Clax's canonical manifest of it, which
// web/bridge/test/pack-conformance.test.ts holds this equal to.
import type { Manifest, Schema } from "./values";

const S: Schema = { type: "string" };
const INT: Schema = { type: "integer" };
const ref = (name: string): Schema => ({ $ref: `#/interfaces/${name}` });
const param = (name: string, schema: Schema, optional?: true) => ({ name, ...(optional ? { optional } : {}), schema });
const object = (properties: Record<string, Schema>, required: string[]) => ({ additionalProperties: false as const, properties, required, type: "object" as const });

export const LIBRARY: Manifest = {
  name: "clax",
  operations: [
    { name: "db.collections", params: [], result: { items: S, type: "array" } },
    { name: "db.list", params: [param("collection", S), param("opts", { additionalProperties: false, properties: { cursor: S, limit: INT }, type: "object" }, true)], result: ref("DocPage") },
    { name: "db.get", params: [param("collection", S), param("id", S)], result: { anyOf: [ref("Doc"), { type: "null" }] } },
    { name: "db.query", params: [param("collection", S), param("q", { additionalProperties: {}, type: "object" })], result: { items: ref("Doc"), type: "array" } },
    { name: "db.batch", params: [param("writes", { items: ref("DocWrite"), type: "array" })], result: { items: ref("DocRef"), type: "array" } },
  ],
  interfaces: {
    Doc: object({ data: {}, id: S, version: INT }, ["id", "version", "data"]),
    DocPage: object({ docs: { items: ref("Doc"), type: "array" }, next_cursor: { anyOf: [S, { type: "null" }] } }, ["docs"]),
    DocRef: object({ id: S, version: INT }, ["id", "version"]),
    DocWrite: object({ collection: S, data: { additionalProperties: {}, type: "object" }, id: S, if_version: INT, op: { enum: ["set", "update", "delete"] } }, ["op", "collection", "id"]),
  },
};
