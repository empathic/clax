// Connection requests' routes (spec 2026-10-29-remote-instances §3): the
// owner's answer to an agent's request to connect another Clax, and the
// muted instances Settings lists. Every change is the owner's browser's
// (its cookie, never the token); a refusal throws `Refused` with the
// daemon's own message, and an answer held for the owner's confirmation
// throws it with `held`.
import type { InboxItem, InboxRemoteRequest } from "../api";
import { browserCall as call } from "../held";

/** The owner's answer to a request. */
export type RemoteAnswer = "connect" | "not_now" | "never";

/** What answering says: the request after it, and for `connect` the
 * sign-in to approve on the other instance (`verification_url`), and
 * whether its approval page sends this tab back to the request's own page
 * here (`return_to_kept`). */
export type Answered = { request: { status: InboxRemoteRequest["status"] }; verification_url?: string; user_code?: string; return_to_kept?: boolean };

/** Answers connection request `id`, presenting confirmation `confirm` when the answer was held for one. */
export const answerRemote = (id: string, answer: RemoteAnswer, confirm?: string) =>
  call<Answered>(`/api/remotes/requests/${encodeURIComponent(id)}/answer`, "POST", { answer }, confirm);

/** Connect's next step: the approval page (`url`), the code it shows,
 * which the person is told here first so they can compare, and whether
 * that page sends this tab back to the request's own page (`comes_back`:
 * this tab may then go to it; otherwise it is linked). */
export type Approval = { url: string; code: string | null; comes_back: boolean };

/** The approval an answered Connect leads to, or null when it named none.
 * `onward`, the request's page on the origin connected ([`pageOnOrigin`]),
 * goes along as the approval page's `next` (its path there), which that
 * page opens after Approve. */
export function toApproval(a: Answered, onward: string | null = null): Approval | null {
  if (!a.verification_url) return null;
  const comes_back = a.return_to_kept === true;
  return { url: comes_back ? withNext(a.verification_url, onward) : a.verification_url, code: a.user_code ?? null, comes_back };
}

function withNext(url: string, onward: string | null): string {
  if (!onward) return url;
  try {
    const u = new URL(url), to = new URL(onward);
    if (u.origin !== to.origin) return url;
    u.searchParams.set("next", to.pathname + to.search + to.hash);
    return u.href;
  } catch { return url; }
}

/** Connection request `id`'s inbox item, or null when it is gone. */
export async function remoteRequestItem(id: string): Promise<InboxItem | null> {
  const page = await call<{ items: InboxItem[] }>("/api/inbox?kind=remote_request&read=all&limit=200");
  return page.items.find(i => i.remote_request?.id === id) ?? null;
}

/** How request `id` stands once it is no longer open, or after `wait` seconds. */
export const waitRemote = (id: string, wait: number) =>
  call<{ status: InboxRemoteRequest["status"]; retry_after_s?: number }>(`/api/remotes/requests/${encodeURIComponent(id)}?wait=${wait}`);

/** The page a connected request was for, when its address is on the
 * origin just connected: the one address from an agent the browser is
 * sent on to. */
export function pageOnOrigin(r: Pick<InboxRemoteRequest, "url" | "origin">): string | null {
  if (!r.url) return null;
  try {
    const u = new URL(r.url);
    return (u.protocol === "https:" || u.protocol === "http:") && u.origin === new URL(r.origin).origin ? u.href : null;
  } catch { return null; }
}

/** A muted Clax instance: its origin and when it was muted. */
export type RemoteMute = { origin: string; muted_at: string };

/** The instances muted with "Never for this Clax", newest first. */
export const remoteMutes = () => call<{ mutes: RemoteMute[] }>("/api/remotes/mutes");

/** Unmutes `origin`: its agents may ask again. */
export const unmuteRemote = (origin: string) =>
  call<{ origin: string; unmuted: boolean }>(`/api/remotes/mutes/${encodeURIComponent(origin)}`, "DELETE");
