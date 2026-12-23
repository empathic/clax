// A Clax page's reporter, for a page that Clax itself frames on a path (a
// trusted host's `[serve] trusted_host_frames`): the tag says
// `data-auth="clax:page"`. Such a frame's origin is opaque: it sends
// `Origin: null` and no cookie, so it can neither ask Clax for a token nor
// present one where the queue checks the token's origin. The shell framing it
// can, and does, through its `reporter` capability (web/shell/src/caps/
// reporter.ts): it mints with the signed-in person's session (`POST
// /api/queues/<qid>/page-reporter-token`) and relays the signed reporter
// calls as they are, from Clax's own origin, which the queue must list.
//
// This side hands the capability protocol's `clax:call` to the page's own
// bridge, which passes it to the shell, and takes an answer only from the
// parent window at the instance's origin, under an id of its own.
import { type Fetch, readJson } from "../../sdk/src/client";
import type { ReporterAuth } from "../../sdk/src/reporter";
import type { ReporterToken } from "../../sdk/src/types";

/** The `data-auth` that asks Clax for a page token through the shell. */
export const PAGE_AUTH = "clax:page";

type Answer = { status: number; headers: [string, string][]; body: ArrayBuffer };
type CallResult = { type: "clax:call-result"; id: string; ok: boolean; value?: Answer; error?: { code?: string; message?: string } };

let seq = 0;

/** `auth` and `fetch` for a framed Clax page filing into `queue` on `instance`. */
export function pageRelay(win: Window, instance: string, queue: string): { auth: ReporterAuth; fetch: Fetch } {
  const origin = new URL(instance).origin;
  const parent = win.parent;
  if (!parent || parent === win) throw new Error("Clax: data-auth=\"clax:page\" works only in a page Clax frames");

  const call = (req: { method: string; path: string; headers: [string, string][]; body: ArrayBuffer | null }): Promise<Answer> =>
    new Promise((resolve, reject) => {
      const id = `overlay:${++seq}`;
      const on = (e: MessageEvent) => {
        if (e.source !== parent || e.origin !== origin) return;
        const m = e.data as Partial<CallResult> | null;
        if (!m || m.type !== "clax:call-result" || m.id !== id) return;
        win.removeEventListener("message", on);
        if (m.ok && m.value) resolve(m.value);
        else reject(new Error(`Clax could not relay the report call: ${m.error?.code ?? "error"}${m.error?.message ? ` (${m.error.message})` : ""}`));
      };
      win.addEventListener("message", on);
      // To this page's own bridge, which passes it to the shell (bridge.ts): the shell takes a framed page's messages from its bridge alone.
      win.postMessage({ type: "clax:call", id, ns: "reporter", method: "fetch", args: [req] }, "*");
    });

  const answer = (a: Answer) => new Response(a.status === 204 || a.status === 304 ? null : a.body, { status: a.status, headers: a.headers });

  const fetch: Fetch = async (input, init) => {
    const url = new URL(input, instance);
    if (url.origin !== origin) throw new TypeError(`Clax relays only calls to ${origin}, not ${url.origin}`);
    const headers = [...new Headers(init.headers ?? {})] as [string, string][];
    const body = init.body == null ? null : await new Response(init.body as BodyInit).arrayBuffer();
    return answer(await call({ method: init.method ?? "GET", path: url.pathname + url.search, headers, body }));
  };

  const auth: ReporterAuth = async (publicKey, trace) => {
    const headers: [string, string][] = [["content-type", "application/json"], ...(trace ? [["traceparent", trace.traceparent] as [string, string]] : [])];
    const body = new TextEncoder().encode(JSON.stringify({ public_key: publicKey })).buffer as ArrayBuffer;
    // A refusal keeps the instance's own code, which the overlay words
    // (`wrong_origin`) and the reporter acts on (`invalid_key`).
    return readJson<ReporterToken>(answer(await call({ method: "POST", path: `/api/queues/${encodeURIComponent(queue)}/page-reporter-token`, headers, body })));
  };

  return { auth, fetch };
}
