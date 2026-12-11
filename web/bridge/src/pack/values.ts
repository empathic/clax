// Values checked against a surface written in the manifest notation (the
// canonical manifest a pack's descriptor carries, crates/clax-surface's
// lib.rs "The manifest notation"): what `Operation::check_args` and
// `check_result` accept and refuse (crates/clax-surface/src/value.rs), for
// values that came through JSON, as a run's do. The page's runtime of a
// pack's library (pack/run.ts) checks a call's arguments and its result
// with it, and each inner call's arguments against the declaration of a
// library's `clax`. Agreement with the Rust checker is held by the
// conformance fixture (crates/clax-pack-run/conformance/page); the
// messages are this file's own.
//
// What is the same: `string`, `number`, `integer` (a number whose JSON
// a reader takes as a whole number: its JSON digits from -2^63 to 2^64 - 1),
// `boolean`, `null`, `unknown`, literals, arrays, records, inline objects
// and interfaces (with `extends`; a key no field names is refused, an
// optional field that is `null` is as left out), unions (a value fits
// when one alternative does), `clax:Instruction` (a string), and
// `clax:Content`/`clax:Image` as a script holds them; a value nested more
// than `VALUE_DEPTH` arrays and objects deep is refused. The Rust
// checker's budget of work (`Limits::value_nodes`, a million units) is
// not counted: no value under the size limits of a call reaches it.

/** `clax_surface::Limits::default().value_depth`. */
export const VALUE_DEPTH = 128;

export type Schema = Record<string, unknown>;
type Interface = { type?: "object"; additionalProperties?: false; properties?: Record<string, Schema>; required?: string[]; extends?: string[]; description?: string };
/** An operation of a manifest: its name below the surface, parameters and result. */
export type ManifestOp = { name: string; description?: string; access?: string; throws?: string[]; params?: { name: string; schema: Schema; optional?: boolean }[]; result: Schema };
export type Manifest = { clax_surface?: number; name: string; rules?: string; operations?: (ManifestOp | { namespace: string; rules?: string })[]; interfaces?: Record<string, Interface>; kinds?: unknown[] };

/** The fields of a `Content` a script holds; those it must hold. */
const HELD = ["id", "media_type", "bytes", "sha256", "name", "width", "height", "meta"];
const HELD_REQUIRED = ["id", "media_type", "bytes", "sha256"];
/** `clax_surface::IMAGE_MEDIA_TYPES`. */
const IMAGE_MEDIA_TYPES = ["image/png", "image/jpeg", "image/webp", "image/gif"];

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
/** Whether `v`'s JSON, as JSON.stringify writes it, is digits a JSON reader
 * takes as a whole number: serde_json's i64 or u64 (-2^63 to 2^64 - 1). A
 * double near -2^63 is written with digits past i64's least, so it is none. */
const isInt = (v: unknown) => {
  if (typeof v !== "number" || !Number.isInteger(v)) return false;
  const text = JSON.stringify(v);
  if (!/^-?[0-9]+$/.test(text)) return false;
  const n = BigInt(text);
  return n >= -(2n ** 63n) && n < 2n ** 64n;
};
const isU64 = (v: unknown) => isInt(v) && (v as number) >= 0;

/** Why a value is refused: a place in it and what is wrong there. */
export class ValueRefusal extends Error {}

/** The operation `name` (below the surface) of `m`, if it has one. */
export function operationOf(m: Manifest, name: string): ManifestOp | undefined {
  return m.operations?.find((o): o is ManifestOp => "name" in o && o.name === name);
}

/** The fields of interface `name` of `m`, its own after those it extends. */
function fieldsOf(m: Manifest, name: string, seen: Set<string> = new Set()): { properties: Record<string, Schema>; required: Set<string> } {
  const i = m.interfaces?.[name];
  const properties: Record<string, Schema> = {};
  const required = new Set<string>();
  if (!i || seen.has(name)) return { properties, required };
  seen.add(name);
  for (const base of i.extends ?? []) {
    const b = fieldsOf(m, base, seen);
    Object.assign(properties, b.properties);
    for (const r of b.required) required.add(r);
  }
  Object.assign(properties, i.properties ?? {});
  for (const r of i.required ?? []) required.add(r);
  return { properties, required };
}

/** Whether `v` fits `schema` of manifest `m`, `depth` arrays and objects in. */
function fits(m: Manifest, schema: Schema, v: unknown, depth: number): boolean {
  if (depth > VALUE_DEPTH) throw new ValueRefusal(`it is nested more than ${VALUE_DEPTH} deep, the limit`);
  if ("anyOf" in schema) return (schema.anyOf as Schema[]).some(alt => fits(m, alt, v, depth));
  if ("enum" in schema) return (schema.enum as unknown[]).some(lit => lit === v);
  if ("const" in schema) return schema.const === v;
  const ref = schema.$ref;
  if (typeof ref === "string") {
    if (ref === "clax:Instruction") return typeof v === "string";
    if (ref === "clax:Int") return isInt(v);
    if (ref === "clax:Content" || ref === "clax:Image") return content(v, ref === "clax:Image");
    const name = ref.startsWith("#/interfaces/") ? ref.slice("#/interfaces/".length) : null;
    if (name === null || !m.interfaces || !Object.hasOwn(m.interfaces, name)) return false;
    const { properties, required } = fieldsOf(m, name);
    return object(m, properties, required, v, depth);
  }
  switch (schema.type) {
    case undefined: return true;
    case "string": return typeof v === "string";
    case "number": return typeof v === "number";
    case "integer": return isInt(v);
    case "boolean": return typeof v === "boolean";
    case "null": return v === null;
    case "array": return Array.isArray(v) && v.every(x => fits(m, schema.items as Schema, x, depth + 1));
    case "object": {
      if (!isObject(v)) return false;
      const extra = schema.additionalProperties;
      if (extra !== false && extra !== undefined) return Object.values(v).every(x => fits(m, extra as Schema, x, depth + 1));
      return object(m, (schema.properties ?? {}) as Record<string, Schema>, new Set((schema.required ?? []) as string[]), v, depth);
    }
    default: return false;
  }
}

/** An object against an object type: each key a field, each required one
 * present, each value of its field's type (an optional `null` is left out). */
function object(m: Manifest, properties: Record<string, Schema>, required: Set<string>, v: unknown, depth: number): boolean {
  if (!isObject(v)) return false;
  for (const k of Object.keys(v)) if (!Object.hasOwn(properties, k)) return false;
  for (const [k, t] of Object.entries(properties)) {
    if (!Object.hasOwn(v, k)) {
      if (required.has(k)) return false;
      continue;
    }
    if (v[k] === null && !required.has(k)) continue;
    if (!fits(m, t, v[k], depth + 1)) return false;
  }
  return true;
}

/** A whole handle to stored bytes, as a script holds one. */
function content(v: unknown, image: boolean): boolean {
  if (!isObject(v)) return false;
  if (Object.keys(v).some(k => !HELD.includes(k))) return false;
  for (const k of HELD) {
    const x = v[k];
    if (x === undefined || x === null) {
      if (HELD_REQUIRED.includes(k)) return false;
      continue;
    }
    const ok = k === "bytes" || k === "width" || k === "height" ? isU64(x) : k === "meta" ? isObject(x) : typeof x === "string";
    if (!ok) return false;
  }
  return !image || IMAGE_MEDIA_TYPES.includes(v.media_type as string);
}

/** Whether `v` fits `schema` of `m`; a value nested too deep throws. */
function accepts(m: Manifest, schema: Schema, v: unknown): boolean {
  return fits(m, schema, v, 0);
}

/** `op`'s arguments `args`, one for each parameter (`null` for an
 * optional one left out), as `Operation::check_args` gives them back: a
 * trailing `null` past the required parameters is not passed. Throws a
 * `ValueRefusal` naming what is wrong. */
export function checkArgs(m: Manifest, op: ManifestOp, args: unknown[], dotted: string): unknown[] {
  const params = op.params ?? [];
  const required = params.filter(p => !p.optional).length;
  let passed = args.length;
  while (passed > required && args[passed - 1] === null) passed--;
  if (passed > params.length) throw new ValueRefusal(`clax.${dotted}: takes at most ${params.length} argument${params.length === 1 ? "" : "s"}, got ${passed}`);
  return params.map((p, i) => {
    const v = i < args.length ? args[i] : null;
    if (v === null && p.optional) return null;
    if (v === null || i >= passed) throw new ValueRefusal(`clax.${dotted}: argument ${i + 1} (${p.name}) is missing`);
    let ok: boolean;
    try {
      ok = accepts(m, p.schema, v);
    } catch (e) {
      throw new ValueRefusal(`clax.${dotted}: argument ${i + 1} (${p.name}) ${(e as Error).message}`);
    }
    if (!ok) throw new ValueRefusal(`clax.${dotted}: argument ${i + 1} (${p.name}) is not of its type`);
    return v;
  });
}

/** Throws a `ValueRefusal` unless `v` is a result of `op`. */
export function checkResult(m: Manifest, op: ManifestOp, v: unknown, dotted: string): void {
  let ok: boolean;
  try {
    ok = accepts(m, op.result, v);
  } catch (e) {
    throw new ValueRefusal(`clax.${dotted}: the result ${(e as Error).message}`);
  }
  if (!ok) throw new ValueRefusal(`clax.${dotted}: the result is not of its type`);
}
