// `clax.pack(name)` (web/contract/clax/1.1/clax.d.ts `Clax.pack`; the Pack
// API reference, section 7): a pack of this clax, as the version the page is
// carries it, with one async function per library operation. Loaded on the
// page's first clax.pack(), never before; the site's client is the
// `origin` part's (`pageSite`), so a page the Clax app serves sends its
// batch by the shell as its `db` writes go.
//
// The site describes the pack (`/_clax/api/packs/<name>?version=<n>`) and
// serves its library as a module (`…/lib.mjs`, section 6.1), which Clax
// makes from that version's `lib.js` and the modules it imports; it is imported from the page's own origin, as a
// script under the page's content policy, and nothing else is evaluated.
// Each call runs it with its own `clax` (pack/run.ts).
import type { Site } from "../caps/origin";
import { API } from "../caps/origin-client";
import { describePack, libraryDocs } from "../pack/docs";
import { type Descriptor, type Lib, packNamespace } from "../pack/run";

/** Imports the module at `url` (a test passes its own). */
export type Load = (url: string) => Promise<{ default?: unknown }>;

const load: Load = url => import(/* @vite-ignore */ url);

/** The pack `name` of version `version`: its descriptor, its module's
 * function and the URL it was imported from (none without a library), or
 * null where it cannot be had (said on the console). */
async function loadOne(name: string, site: Site, version: number, importer: Load): Promise<{ d: Descriptor; lib: Lib | null; url?: string } | null> {
  let d: Descriptor | null;
  try {
    d = (await describePack(site.client, name, version)) as Descriptor | null;
  } catch (e) {
    console.warn(`clax: the pack ${name} could not be read`, e);
    return null;
  }
  if (!d || d.name !== name) return null;
  let lib: Lib | null = null;
  let url: string | undefined;
  if (d.library.length) {
    // The module at the address the site names, which names its text's
    // SHA-256 (so a browser's cache keeps one text under one address), on
    // this page's own origin and nowhere else.
    const at = `packs/${encodeURIComponent(name)}/lib.mjs?version=${version}&sha256=`;
    if (typeof d.module !== "string" || !d.module.startsWith(at) || !/^[0-9a-f]{64}$/.test(d.module.slice(at.length))) return null;
    url = new URL(API + d.module, location.origin).href;
    try {
      const m = await importer(url);
      if (typeof m.default !== "function") throw new Error("the module has no default function");
      lib = m.default as Lib;
    } catch (e) {
      console.warn(`clax: the library of the pack ${name} could not load`, e);
      return null;
    }
  }
  return { d, lib, ...(url === undefined ? {} : { url }) };
}

/** The pack `name` of version `version` of this clax, as `clax.pack`
 * resolves it: its namespace, or null for a name that is no pack of that
 * version, a version that is none (0), a site that does not answer, or a
 * module the page cannot load (its content policy refuses `'self'`
 * scripts, say), which it says on the console. A pack without a library
 * gives an object with no functions. The packs its library calls (6.6),
 * transitively, are loaded with it, each as the same version of the clax
 * carries it (a pack is part of the clax's source, so the page runs no
 * other hash), or the pack is null. */
export async function packFor(name: unknown, site: Site, version: number, importer: Load = load): Promise<unknown> {
  if (typeof name !== "string" || name === "" || !Number.isInteger(version) || version < 1) return null;
  const tree = new Map<string, { d: Descriptor; lib: Lib | null; url?: string }>();
  const todo = [name];
  while (todo.length) {
    const next = todo.pop()!;
    if (tree.has(next)) continue;
    const one = await loadOne(next, site, version, importer);
    if (!one) return null;
    tree.set(next, one);
    todo.push(...Object.keys(one.d.needs.packs ?? {}));
  }
  const top = tree.get(name)!;
  return packNamespace(top.d, top.lib, libraryDocs(site.client), tree);
}
