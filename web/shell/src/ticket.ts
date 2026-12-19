// A browser's ticket for a clax's shell object. On a hosted instance,
// `POST /api/hosted/ticket` answers `{ticket, expires}` (`expires` in Unix
// seconds) for the browser's live session, 401 `sign_in_required` without
// one; a local daemon has no such route (404). The Worker sends a request
// to the clax's own shell object only when it carries a ticket (the
// `TICKET_HEADER` on a fetch, the `TICKET_PARAM` on a WebSocket's address)
// and no `Authorization`; one without a ticket goes to the instance,
// which serves it as before, so every caller here goes on without one.
//
// A source keeps its ticket until `RENEW_S` before it expires, shares one
// request among the callers that ask meanwhile, and after a 404 asks no more
// for its life; after a 401 it asks again only once `forget` says the caller
// may have changed. No imports, so the stream worker carries only these lines.

/** The header a fetch carries its ticket in. */
export const TICKET_HEADER = "x-clax-ticket";
/** The query parameter a WebSocket's address carries its ticket in. */
export const TICKET_PARAM = "ticket";
/** Seconds before its `expires` a ticket is replaced: a request made with
 * it, or a stream opened with it, reaches the object well within its life. */
export const RENEW_S = 60;
/** Seconds before its `expires` a ticket is still sent when no request can
 * wait for a new one (`cached`: a report made while the page leaves). */
const LAST_S = 5;

export type Tickets = {
  /** A ticket that lives at least `RENEW_S` more, or null when none can be had. */
  get(): Promise<string | null>;
  /** The ticket held now, if it lives `LAST_S` more; asks for none. */
  cached(): string | null;
  /** What `get` would answer at once: a ticket that lives `RENEW_S` more,
   * null when none can be had, undefined when it must ask. */
  known(): string | null | undefined;
  /** Drops the ticket held, and a 401's "none": the caller may have changed. */
  forget(): void;
};

/** A ticket source that asks with `fetchFn` at `base` (default: this origin),
 * telling time by `now` (milliseconds). */
export function ticketSource(fetchFn: typeof fetch = (...a) => fetch(...a), base = "", now: () => number = () => Date.now()): Tickets {
  let held: { ticket: string; expires: number } | null = null;
  /** Why none is asked for: no such route (404, for good), or no session (401). */
  let none: 404 | 401 | null = null;
  let asking: Promise<string | null> | null = null;
  const live = (s: number) => (held && now() / 1000 < held.expires - s ? held.ticket : null);
  const ask = async (): Promise<string | null> => {
    try {
      const res = await fetchFn(`${base}/api/hosted/ticket`, { method: "POST", credentials: "same-origin", cache: "no-store", headers: { "content-type": "application/json" }, body: "{}" });
      if (res.status === 404 || res.status === 401) { none = res.status === 404 ? 404 : 401; return null; }
      const b = res.ok ? await res.json() as { ticket?: unknown; expires?: unknown } : null;
      if (typeof b?.ticket !== "string" || typeof b.expires !== "number") return null;
      held = { ticket: b.ticket, expires: b.expires };
      return b.ticket;
    } catch {
      return null;
    }
  };
  return {
    get() {
      const t = live(RENEW_S);
      if (t || none) return Promise.resolve(t);
      return asking ??= ask().finally(() => { asking = null; });
    },
    cached: () => live(LAST_S),
    known: () => live(RENEW_S) ?? (none ? null : undefined),
    forget() {
      held = null;
      if (none === 401) none = null;
    },
  };
}

/** `url` with `ticket` as its `TICKET_PARAM`; unchanged without one. */
export function withTicket(url: string, ticket: string | null): string {
  return ticket ? `${url}${url.includes("?") ? "&" : "?"}${TICKET_PARAM}=${encodeURIComponent(ticket)}` : url;
}

/** `h` with `ticket` as its `TICKET_HEADER`; unchanged without one. */
export function ticketed(h: Record<string, string>, ticket: string | null): Record<string, string> {
  return ticket ? { ...h, [TICKET_HEADER]: ticket } : h;
}

/** The page's own source. */
export const pageTickets: Tickets = /* @__PURE__ */ ticketSource();
