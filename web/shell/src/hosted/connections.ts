// Where a sign-in by a connection starts (crates/clax-server, the
// connections' routes): a link to `GET /auth/{id}`, with `?next=<path>` for
// where the sign-in returns to (a path `./next` `safeNext` took); or, for a
// connection whose sign-in starts from a handle (`needs_handle`: Bluesky's),
// a form posted to `/auth/{id}` with the fields `hint`, the handle or DID
// typed, and `next`. The server takes a hint from that form alone, never
// from a link, which would name its author's choice of account. The hint is
// optional: without one, a Bluesky sign-in starts at bsky.social.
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

/** The address that starts a sign-in with `c`, returning to `next`: a link's,
 * or, with no `next`, the action of `c`'s form (`signInFields`). */
export function signInHref(c: Connection, next: string | null): string {
  return `/auth/${encodeURIComponent(c.id)}${next === null ? "" : `?next=${encodeURIComponent(next)}`}`;
}

/** What the form of a connection that takes a handle posts, by field name:
 * the handle typed, unless empty, and `next`, unless null. */
export function signInFields(typed: string | null | undefined, next: string | null): [name: string, value: string][] {
  const fields: [string, string][] = [];
  const hint = handleHint(typed);
  if (hint) fields.push(["hint", hint]);
  if (next !== null) fields.push(["next", next]);
  return fields;
}

/** The connections' labels as a person reads them: "GitHub", "GitHub or Bluesky", "GitHub, Bluesky or Acme". */
export function labelList(cs: readonly Connection[]): string {
  const ls = cs.map(c => c.label);
  return ls.length <= 1 ? (ls[0] ?? "") : `${ls.slice(0, -1).join(", ")} or ${ls.at(-1)}`;
}
