// A framed page's report calls, relayed for it by the shell that frames it on
// a path (`[serve] trusted_host_frames`). Such a frame is sandboxed without
// `allow-same-origin`: its origin is opaque, it sends `Origin: null` and no
// cookie, so it can neither mint a reporter token nor present one where the
// queue checks the token's origin. The shell can: it is on Clax's own origin,
// with the signed-in person's session.
//
// Only two kinds of call pass, both to this shell's own host:
// - `POST /api/queues/<qid>/page-reporter-token`, with the shell's session
//   (credentials same-origin): it mints a token for the person signed in,
//   bound to this shell's origin, which the queue must list (docs/feedback.md);
// - `/api/queues/<qid>/reporter/…`, with no credentials: the token and the
//   page's signature go byte-exact, so the daemon checks them as it would the
//   page's own request.
// Headers other than Content-Type, Accept, a `Clax-Reporter` Authorization,
// Clax-Signature and traceparent are dropped; the shell adds nothing.
import { onPathFrames } from "../origin";
import { CapError } from "./errors";
import type { HandlerFactory } from "./host";
import { relayUrl } from "./relay-path";

/** The report call a page asks for. */
export type ReporterFetch = { method: string; path: string; headers: [string, string][]; body: ArrayBuffer | null };
/** Its answer. */
export type ReporterAnswer = { status: number; headers: [string, string][]; body: ArrayBuffer };

const ID = "[0-9A-Za-z_-]+";
const MINT = new RegExp(`^/api/queues/${ID}/page-reporter-token$`);
/** The reporter's own routes (crates/clax-server/src/routes/queue_reporter.rs),
 * one by one: a new one is relayed once it is listed here. */
const REPORTER = new RegExp(`^/api/queues/${ID}/reporter/(badge|previews|view-link|reports(/${ID}(/(clip|comments|comments/${ID}/clip|diagnostics|reopen|seen|verify))?)?)$`);
const METHODS = new Set(["GET", "POST", "PUT", "PATCH", "DELETE"]);
const KEPT = new Set(["content-type", "accept", "authorization", "clax-signature", "traceparent"]);

/** `v` as a report call this view may relay, else `invalid_argument`. */
export function reporterFetch(v: unknown): Omit<ReporterFetch, "path"> & { url: string; mint: boolean } {
  const r = (v ?? {}) as Partial<ReporterFetch>;
  const method = typeof r.method === "string" ? r.method.toUpperCase() : "";
  const path = typeof r.path === "string" ? r.path : "";
  if (!METHODS.has(method)) throw new CapError("invalid_argument", `${String(r.method)} is not a method of a queue's reporter API`);
  const minting = method === "POST" ? relayUrl(location.origin, path, MINT) : null;
  const mint = minting !== null;
  const url = minting ?? relayUrl(location.origin, path, REPORTER);
  if (url === null) throw new CapError("invalid_argument", `'${path}' is not a path of a queue's reporter API`);
  const headers = (Array.isArray(r.headers) ? r.headers : [])
    .filter((h): h is [string, string] => Array.isArray(h) && typeof h[0] === "string" && typeof h[1] === "string" && KEPT.has(h[0].toLowerCase()))
    // Only the reporter scheme: the shell never forwards a bearer the page made up.
    .filter(([k, val]) => k.toLowerCase() !== "authorization" || (!mint && /^Clax-Reporter /.test(val)));
  // By tag, not `instanceof`: a structured clone's buffer may come from another realm.
  const isBuffer = Object.prototype.toString.call(r.body) === "[object ArrayBuffer]";
  const body = isBuffer && (r.body as ArrayBuffer).byteLength > 0 ? (r.body as ArrayBuffer) : null;
  return { method, url, headers, body, mint };
}

export const reporterHandler: HandlerFactory = () => ({
  async call(method, args) {
    if (method !== "fetch") throw new CapError("capability_removed", `reporter.${String(method)} is not part of this runtime`);
    if (!onPathFrames()) throw new CapError("capability_removed", "only a shell framing on a path relays a page's report calls");
    const r = reporterFetch(args[0]);
    let res: Response;
    try {
      res = await fetch(r.url, {
        method: r.method,
        // The address checked is the only one asked.
        redirect: "error",
        headers: r.headers,
        body: r.method === "GET" ? null : r.body,
        credentials: r.mint ? "same-origin" : "omit",
        cache: "no-store",
      });
    } catch (e) {
      throw new CapError("unavailable", `Clax could not be reached: ${e instanceof Error ? e.message : String(e)}`);
    }
    return { status: res.status, headers: [...res.headers], body: await res.arrayBuffer() } satisfies ReporterAnswer;
  },
});
