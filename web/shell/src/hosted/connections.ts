// Where a sign-in by a connection starts (crates/clax-server, the
// connections' routes): `GET /auth/{id}`, with `?next=<path>` for where the
// sign-in returns to (a path `./next` `safeNext` took) and, for a connection
// whose sign-in starts from a handle (`needs_handle`: Bluesky's), `&hint=`
// with the handle or DID typed. The hint is optional: without one, a
// Bluesky sign-in starts at bsky.social.
import type { Connection, HostedMe } from "./api";

/** GitHub, as a server older than connections offers it (`github: true`). */
export const GITHUB: Connection = { id: "github", protocol: "github", label: "GitHub", needs_handle: false };
/** The ways to sign in `who` (a `GET /api/hosted/me` answer) offers: its
 * `connections`, else GitHub alone when an older server says `github: true`,
 * else none. */
export function connectionsOf(who: HostedMe | null | undefined): Connection[] {
  if (!who) return [];
  if (Array.isArray(who.connections)) return who.connections;
  return who.github ? [GITHUB] : [];
}

/** A typed handle as a hint: trimmed, without one leading `@`; empty when nothing is left. */
export function handleHint(raw: string | null | undefined): string {
  return (raw ?? "").trim().replace(/^@/, "").trim();
}

/** The address that starts a sign-in with `c`, returning to `next`, with
 * `hint` when `c` takes one and it is not empty. */
export function signInHref(c: Connection, next: string | null, hint?: string | null): string {
  const q: string[] = [];
  if (next !== null) q.push(`next=${encodeURIComponent(next)}`);
  const h = c.needs_handle ? handleHint(hint) : "";
  if (h) q.push(`hint=${encodeURIComponent(h)}`);
  return `/auth/${encodeURIComponent(c.id)}${q.length ? `?${q.join("&")}` : ""}`;
}

/** The connections' labels as a person reads them: "GitHub", "GitHub or Bluesky", "GitHub, Bluesky or Acme". */
export function labelList(cs: readonly Connection[]): string {
  const ls = cs.map(c => c.label);
  return ls.length <= 1 ? (ls[0] ?? "") : `${ls.slice(0, -1).join(", ")} or ${ls.at(-1)}`;
}
