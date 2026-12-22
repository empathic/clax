// A framed page's calls to its own site's API, relayed for it in the Clax
// app. The bridge calls its site's `/_clax/api/…` itself (web/bridge/src/caps/
// origin-client.ts), but no WebView of the app hands its scheme a request's
// body (Android's `shouldInterceptRequest` has none), so in the app a write
// cannot go by the scheme: the bridge sends it here instead (`site.fetch`),
// and the shell's transport takes it to the app (transport.ts, a `call`
// naming the site), which asks the site as the page's own frame would: with
// the site's session and origin, which the app's core keeps for that site,
// never the owner's.
//
// It goes only to the site of the artifact this view frames (`CapEnv.aid`,
// whose frame alone the shell takes messages from), only under
// `/_clax/api/`, with only the request's `Content-Type` and `Accept`: the
// page names no other site, and the shell adds nothing of its own.
import { FRAME_PATH, onPathFrames } from "../origin";
import { hostEmbed } from "../transport";
import { CapError } from "./errors";
import type { HandlerFactory } from "./host";
import { relayUrl } from "./relay-path";

/** The site call a page asks for. */
export type SiteFetch = { method: string; path: string; headers: [string, string][]; body: ArrayBuffer | null };
/** Its answer. */
export type SiteAnswer = { status: number; headers: [string, string][]; body: ArrayBuffer };

const METHODS = new Set(["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"]);
const KEPT = new Set(["content-type", "accept"]);
/** `docs` and what is under it: segments of the characters a document's name
 * may have (`segment_ok` in crates/clax-core/src/db.rs), of which
 * `encodeURIComponent` encodes `:`, `@` and `+` alone. */
const DOCS = "docs(/([\\w.~:@+-]|%3A|%40|%2B)+)*";
/** The site API's routes (crates/clax-server/src/routes/site_api.rs), one by
 * one, but its room, a WebSocket: a new one is relayed once it is listed here. */
const API_PATH = new RegExp(`^/_clax/api/(whoami|artifact|${DOCS}|docs:(batch|acquire|str_replace)|assets(/[0-9A-Za-z]+)?|read/[0-9a-z]+/${DOCS})$`);

/** `v` as a site call this view may relay to the site at `root`, else `invalid_argument`. */
function siteFetch(v: unknown, root: string): Omit<SiteFetch, "path"> & { url: string } {
  const r = (v ?? {}) as Partial<SiteFetch>;
  const method = typeof r.method === "string" ? r.method.toUpperCase() : "";
  const path = typeof r.path === "string" ? r.path : "";
  if (!METHODS.has(method)) throw new CapError("invalid_argument", `${String(r.method)} is not a method of the site's API`);
  const url = relayUrl(root, path, API_PATH);
  if (url === null) throw new CapError("invalid_argument", `'${path}' is not a path of the site's API`);
  const headers = (Array.isArray(r.headers) ? r.headers : [])
    .filter((h): h is [string, string] => Array.isArray(h) && typeof h[0] === "string" && typeof h[1] === "string" && KEPT.has(h[0].toLowerCase()));
  const body = r.body instanceof ArrayBuffer && r.body.byteLength > 0 ? r.body : null;
  return { method, url, headers, body };
}

export const siteHandler: HandlerFactory = env => ({
  async call(method, args) {
    if (method !== "fetch") throw new CapError("capability_removed", `site.${String(method)} is not part of this runtime`);
    const embed = hostEmbed();
    const onPath = !embed && onPathFrames();
    if (!embed && !onPath) throw new CapError("capability_removed", "only the Clax app, or a shell framing on a path, relays a page's site calls");
    // A frame on a path (`[serve] trusted_host_frames`): its site is a path
    // of this shell's own host, which the shell asks as itself
    // (same-origin), its credentials the shell's.
    const r = siteFetch(args[0], embed ? embed.content.replace("{id}", env.aid) : `${location.origin}${FRAME_PATH}${encodeURIComponent(env.aid)}`);
    let res: Response;
    try {
      // `redirect`: the address checked is the only one asked.
      res = await fetch(r.url, { method: r.method, redirect: "error", headers: r.headers, body: r.method === "GET" || r.method === "HEAD" ? null : r.body });
    } catch (e) {
      throw new CapError("unavailable", `the site could not be reached: ${e instanceof Error ? e.message : String(e)}`);
    }
    return { status: res.status, headers: [...res.headers], body: await res.arrayBuffer() } satisfies SiteAnswer;
  },
});
