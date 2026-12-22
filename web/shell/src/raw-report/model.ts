// The report page's model (`/report/<id>?v=<n>&file=<path>`): where a Clax
// page opened at its own address reports (web/overlay/src/raw-page.ts).
//
// That page is sandboxed and untrusted, and any page can open this one, so
// the address is only a claim of what is on show. Everything else is read
// from Clax, as the person signed in: the title, and the queue, which is the
// one the stored version's own `data-auth="clax:page"` tag names. The page
// supplies no text, and nothing is minted or sent before the person's Send.
import { PAGE_AUTH } from "../../../overlay/src/page-relay";
import { snippetFromTag } from "../../../overlay/src/loader";
import { PAGE_ANCHOR } from "../../../overlay/src/model";
import { readJson } from "../../../sdk/src/client";
import type { NewReport } from "../../../sdk/src/reporter";
import { ReporterClient } from "../../../sdk/src/reporter";
import type { Report, ReporterToken } from "../../../sdk/src/types";

const INDEX = "index.html";

/** The page a report is about: an artifact's version, and its file. */
export interface Seen {
  id: string;
  version: number;
  file: string;
}

/** The page `/report/<id>?v=<n>[&file=<path>]` names, or null when it names none. */
export function seenOf(pathname: string, search: string): Seen | null {
  const m = /^\/report\/([0-9a-z]{12})\/?$/.exec(pathname);
  const q = new URLSearchParams(search);
  const v = q.get("v") ?? "";
  const file = q.get("file") || INDEX;
  if (!m || !/^[1-9]\d{0,8}$/.test(v)) return null;
  // A path of the version's own files, so the read below stays under them.
  if (file.length > 1024 || /[\\\p{Cc}]/u.test(file) || file.split("/").some(s => s === "" || s === "." || s === "..")) return null;
  return { id: m[1], version: Number(v), file };
}

const encoded = (file: string) => file.split("/").map(encodeURIComponent).join("/");

/** The address of exactly the version seen, as a page the shell frames reports it (so both are one page in the queue). */
export const pageUrl = (origin: string, s: Seen) => `${origin}/_clax/frame/${s.id}/_clax/v/${s.version}/${s.file === INDEX ? "" : encoded(s.file)}`;

/** The queue the page's own install tag names, or null for a page with no
 * such tag for this Clax. The document is parsed, never run. */
export function queueOf(html: string, origin: string): string | null {
  for (const tag of new DOMParser().parseFromString(html, "text/html").querySelectorAll("script")) {
    const s = snippetFromTag(tag, `${origin}/`);
    if (s?.auth !== PAGE_AUTH || s.instance !== origin) continue;
    const queue = s.queue ?? s.container!;
    if (/^[0-9A-Za-z_-]+$/.test(queue)) return queue;
  }
  return null;
}

/** What the report page says before anything is typed. */
export interface Subject {
  seen: Seen;
  title: string;
  queue: string;
  /** The queue's name, for one who may read it; else null. */
  queueName: string | null;
  /** The name the person goes by in Clax, when they gave one. */
  person: string | null;
}

/** Why the page can take no report, in the words shown. */
export class NoSubject extends Error {}

async function get(path: string): Promise<Response> {
  const res = await fetch(path, { credentials: "same-origin", cache: "no-store" });
  if (res.status === 401) throw new NoSubject("You are not signed in to Clax. Sign in, then press Report on the page again.");
  return res;
}

/** Reads what a report about `seen` says, from Clax alone. */
export async function readSubject(seen: Seen, origin: string): Promise<Subject> {
  const base = `/api/artifacts/${seen.id}`;
  const [art, file, queues, me] = await Promise.all([
    get(base), get(`${base}/versions/${seen.version}/files/${encoded(seen.file)}`), get("/api/queues"), get("/api/viewers/me"),
  ]);
  if (!art.ok || !file.ok) throw new NoSubject(`Clax could not read version ${seen.version} of this page, so it can't take a report about it.`);
  const queue = queueOf(await file.text(), origin);
  if (!queue) throw new NoSubject("This page names no queue for reports, so there is nowhere to send one.");
  const title = ((await art.json()) as { artifact?: { title?: string } }).artifact?.title;
  // Names only: without them the queue's ID and "your Clax account" are shown.
  const listed = queues.ok ? ((await queues.json()) as { queues?: { id: string; name: string }[] }).queues : null;
  const viewer = me.ok ? ((await me.json()) as { viewer?: { display_name?: string | null } }).viewer : null;
  return { seen, title: title || seen.id, queue, queueName: listed?.find(q => q.id === queue)?.name ?? null, person: viewer?.display_name || null };
}

/** The report `text` makes about `s`: all of what is sent, and what the page shows. */
export function reportOf(s: Subject, text: string, origin: string): NewReport {
  return {
    url: pageUrl(origin, s.seen),
    title: s.title.slice(0, 300),
    anchor: PAGE_ANCHOR,
    body: text.trim(),
    revision: String(s.seen.version),
    metadata: { artifact: s.seen.id, version: s.seen.version, file: s.seen.file },
  };
}

/** Files `r` into `queue` from Clax's own origin, with a token minted now for the person signed in. */
export function send(queue: string, r: NewReport, origin: string): Promise<Report> {
  const client = new ReporterClient({
    instance: origin, queue,
    auth: async publicKey => readJson<ReporterToken>(await fetch(`/api/queues/${encodeURIComponent(queue)}/page-reporter-token`, {
      method: "POST", credentials: "same-origin", headers: { "content-type": "application/json" }, body: JSON.stringify({ public_key: publicKey }),
    })),
  });
  return client.fileReport(r);
}
