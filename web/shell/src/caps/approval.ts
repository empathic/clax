// The approval bar's copy and its one write: what a version asks for, what
// approving lets the page do, and the PUT that approves the declaration the
// bar showed (plan 2026-10-26-quickstart-d-permissions, Decisions 8 and 9).
import { ApiError, type PendingCapabilities, getArtifact, getToken, listArtifacts } from "../api";
import { readError } from "../trouble";

type Words = { label: string; detail: string };

const WORDS: Record<string, Words> = {
  net: { label: "the internet", detail: "Fetch from the hosts listed, through Clax." },
  sample: { label: "Claude", detail: "Ask Claude, paid for by this machine's Anthropic API key, within a daily spending cap." },
  account: { label: "sign-in", detail: "Sign in people to this page with their Clax account." },
  shell: { label: "Clax's controls", detail: "Point at Clax's own controls, such as Fork and Publish, to guide you through them." },
  notify: { label: "notifications", detail: "Send you notifications through the Clax app." },
  share: { label: "sharing", detail: "Open your device's share sheet from the Clax app." },
  file: { label: "files", detail: "Ask for a file on your device through the Clax app." },
  camera: { label: "the camera", detail: "Use your device's camera through the Clax app." },
  location: { label: "your location", detail: "Read your device's location through the Clax app." },
  frame: { label: "other claxen", detail: "Show these claxen inside this page, each as its own site." },
};

/** The `net.hosts` entry that stands for every host (`ANY_HOST` in `crates/clax-core/src/capabilities.rs`). */
export const ANY_HOST = "*";

/** `hosts` as a person reads them: each by name, and `any site` for the entry that stands for every host. */
export function hostWords(hosts: string[]): string {
  return hosts.map(h => (h === ANY_HOST ? "any site" : h)).join(", ");
}

/** What a hosted member's approval leaves to the owner's answer on the page's first use (the owner's approval writes these grants). */
const ASKS_OWNER = new Set(["net", "sample"]);

/** How the bar, the dialog and the Permissions panel name capability `name`, as the start of a sentence: `The internet`, `Claude`, `Clax's controls`. */
export function capabilityTitle(name: string): string {
  const label = WORDS[name]?.label ?? name;
  return label[0].toUpperCase() + label.slice(1);
}

/** One thing a version asks for: the capability `name`, how the bar names it, and what approving lets the page do. */
export type PendingItem = { name: string; label: string; detail: string };

/** Titles of claxen by ID, as far as this viewer can list them (`claxTitles`). */
export type ClaxTitles = ReadonlyMap<string, string>;

/** The most characters of a clax's title the bar, the dialog and the
 * Permissions panel show; a longer one ends in "…". */
export const TITLE_SHOWN_MAX = 40;

/** A run in a title shaped as a clax's ID (crates/clax-core/src/ids.rs:
 * 12 characters of its alphabet), standing on its own. */
const ID_SHAPED = /(?<![0-9a-z])[0-9a-hjkmnp-tv-z]{12}(?![0-9a-z])/g;

/** How the bar, the dialog and the Permissions panel name clax `id`: its
 * ID, always whole, after its title in quotes where `titles` has it:
 * `“Budget” (8r4m0nay3c5v)`. The title is its author's text, so it is
 * never shown alone and cannot imitate the list it sits in: its double
 * quotes become `'` (so it cannot close the quotes), its brackets and
 * commas a space and each run shaped as an ID `…` (so it cannot spell
 * another entry with a borrowed ID), its runs of white space, control
 * characters and direction marks one space (so it cannot reorder the ID), and it is cut to `TITLE_SHOWN_MAX` characters. */
export function claxName(id: string, titles: ClaxTitles = new Map()): string {
  const t = [...(titles.get(id) ?? "")
    .replace(/[“”„‟"″〝〞＂]/g, "'")
    // oxlint-disable-next-line no-control-regex -- a title's control characters are what is taken out
    .replace(/[\s\u0000-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2066-\u2069]+/g, " ")
    .replace(/[\p{Ps}\p{Pe}<>＜＞,，、﹐﹑､‚٫،]/gu, " ")
    .replace(ID_SHAPED, "…")
    .replace(/ +/g, " ")
    .trim()];
  if (!t.length) return id;
  const shown = t.length > TITLE_SHOWN_MAX ? `${t.slice(0, TITLE_SHOWN_MAX - 1).join("").trimEnd()}…` : t.join("");
  return `“${shown}” (${id})`;
}

/** The titles of the claxen `ids` that this viewer lists, one
 * `GET /api/artifacts?artifact=<ID>` each; an ID not listed (unknown,
 * deleted, or not this viewer's to list), or whose read fails, is left
 * out, so it is named by its ID. */
export async function claxTitles(ids: readonly string[]): Promise<Map<string, string>> {
  const out = new Map<string, string>();
  await Promise.all([...new Set(ids)].map(id => listArtifacts(id).then(l => { const t = l.find(a => a.id === id)?.title; if (t) out.set(id, t); }, () => {})));
  return out;
}

/** Whether `active`, another clax's active declaration, lets clax `own` show
 * it in a frame: its `frame.share` names `own`, or is `"*"`. */
export function letsShow(active: Record<string, unknown>, own: string): boolean {
  const share = (active.frame as { share?: unknown } | null | undefined)?.share;
  return share === "*" || (Array.isArray(share) && share.includes(own));
}

/** What this viewer's reads told of the claxen a page frames: their titles,
 * and the IDs of those that do not let it show them. A clax this viewer may
 * not read, that does not exist, or whose read failed, is in neither. */
export type FramedClaxen = { titles: ClaxTitles; closed: ReadonlySet<string> };

/** Reads the claxen that clax `own` frames, for one opening of what shows
 * them: each by `GET /api/artifacts/<ID>` as the viewer, once however often
 * it is asked for. An answer (404 is one) is kept, so what another clax's
 * maker changes since takes a new reader; a read that failed is not, so the
 * next asks again. */
export function framedReader(own: string): (ids: readonly string[]) => Promise<FramedClaxen> {
  type Read = { title: string; closed: boolean } | null;
  const reads = new Map<string, Promise<Read>>();
  const read = (id: string) => getArtifact(id).then(({ artifact: a }): Read =>
    // A null declaration is one withheld from this viewer: nothing is known of it.
    ({ title: a.title, closed: !!a.capabilities_in_force && !letsShow(a.capabilities_in_force, own) })).catch((e): Read => {
    if (!(e instanceof ApiError && e.status === 404)) reads.delete(id);
    return null;
  });
  return async ids => {
    const titles = new Map<string, string>(), closed = new Set<string>();
    await Promise.all([...new Set(ids)].map(async id => {
      let r = reads.get(id);
      if (!r) reads.set(id, r = read(id));
      const got = await r;
      if (got?.title) titles.set(id, got.title);
      if (got?.closed) closed.add(id);
    }));
    return { titles, closed };
  };
}

/** A line on the framed claxen that do not let the page show them, ending in
 * `id`, the page's own ID, shown as text to copy. */
export type ClosedNote = { text: string; id: string };

/** What the approval dialog and the Permissions panel say of those of `ids`,
 * the claxen that clax `own` lists in `frame.sites`, that do not let it show
 * them (`framed.closed`): which, and what in them changes it.
 * Null when there is none. It has no control: approving for this clax
 * changes nothing in another. */
export function closedNote(ids: readonly string[], own: string, framed: FramedClaxen): ClosedNote | null {
  const closed = ids.filter(id => framed.closed.has(id));
  if (!closed.length) return null;
  const names = closed.map(id => claxName(id, framed.titles)).join(", ");
  return {
    id: own,
    text: closed.length === 1
      ? `${names} does not yet let this clax show it, so its frame stays blocked. To change that, its maker or their agent must publish it with this clax's ID in frame.share:`
      : `${names} do not yet let this clax show them, so their frames stay blocked. To change that, the maker of each, or their agent, must publish it with this clax's ID in frame.share:`,
  };
}

/** The items of `p` (as approved by the owner, or, with `owner` false, by a
 * member whose approval leaves `net` and `sample` to the owner's first ask), in the order the daemon lists them; `net` stands for its
 * new hosts too, and leads when only hosts are new; `frame` stands for the
 * claxen waiting in `frames`, last. The labels of `net` and `frame` name
 * their hosts and claxen, as `describe` in `crates/clax-core/src/capabilities.rs`
 * does; a clax by its ID, after its title where `titles` has it (`claxName`). */
export function pendingItems(p: PendingCapabilities, owner = true, titles: ClaxTitles = new Map()): PendingItem[] {
  const frames = p.frames ?? [];
  const names = p.capabilities.includes("net") || p.hosts.length === 0 ? [...p.capabilities] : ["net", ...p.capabilities];
  if (frames.length && !names.includes("frame")) names.push("frame");
  return names.map(name => {
    const w = WORDS[name] ?? { label: name, detail: `Use ${name}.` };
    const listed = name === "net" && p.hosts.length ? ` (${hostWords(p.hosts)})` : name === "frame" && frames.length ? ` (${frames.map(id => claxName(id, titles)).join(", ")})` : "";
    const detail = name === "net" && p.hosts.includes(ANY_HOST) ? "Fetch from any site on the internet, through Clax." : w.detail;
    return { name, label: w.label + listed, detail: owner || !ASKS_OWNER.has(name) ? detail : `${detail} The owner is asked at the page's first request.` };
  });
}

/** The bar's text: `v4 asks for: the internet (api.example.com), Claude`. */
export function barText(p: PendingCapabilities, titles: ClaxTitles = new Map()): string {
  return `v${p.version} asks for: ${pendingItems(p, true, titles).map(i => i.label).join(", ")}`;
}

/** `PUT /api/artifacts/<id>/capability-approval` for the declaration `p` showed:
 * its version, its digest, and `frames`, the IDs of the waiting frame sites
 * the person was shown (`p.frames`), the only sites the approval covers
 * (left out when none waits, which covers none as well).
 * Rejects with the `ApiError` of a refusal; a 409 (`stale_version`) means a
 * version or declaration came since, so the caller refetches and shows the new bar. */
export async function approveCapabilities(id: string, version: number, declarationSha256: string, frames: readonly string[] = []): Promise<void> {
  const token = await getToken();
  const res = await fetch(`/api/artifacts/${id}/capability-approval`, {
    method: "PUT",
    headers: { "content-type": "application/json", ...(token ? { authorization: `Bearer ${token}` } : {}) },
    body: JSON.stringify({ version, declaration_sha256: declarationSha256, ...(frames.length ? { frames } : {}) }),
  });
  if (!res.ok) throw await readError(res);
}
