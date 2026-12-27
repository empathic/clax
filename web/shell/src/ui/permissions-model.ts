// The Permissions panel's rows: what a page may use, one row each, with how
// to take it back. Built from `GET /api/artifacts/<id>/permissions`.
import { type ClaxTitles, type ClosedNote, type FramedClaxen, capabilityTitle, claxName, closedNote, hostWords, pendingItems } from "../caps/approval";
import type { PermissionState } from "../caps/grants";
import type { PendingCapabilities } from "../api";

/** The daemon's answer to `GET /api/artifacts/<id>/permissions`. */
export type PermissionsView = {
  id: string;
  version: number;
  declared: Record<string, unknown>;
  in_force: Record<string, unknown>;
  approved: { version: number; capabilities: Record<string, unknown>; approved_at: string; by: string } | null;
  pending: PendingCapabilities | null;
  net: { declared: string[]; waiting: string[]; grants: { host: string; granted_at: string }[]; granted: boolean };
  sample: { granted: boolean; granted_at: string | null };
  db_read: { source_id: string; title: string | null; granted_at: string }[];
};

/** One row. `revoke` is a request that takes the permission back, `"local"`
 * for a grant this browser keeps (revoked through the page's capability
 * host), or null where there is nothing to take back. `note` is what the row
 * says of approved claxen that do not let the page show them (`closedNote`). */
export type PermissionRow = { key: string; label: string; state: string; revoke: { method: "DELETE"; path: string } | "local" | null; note?: ClosedNote };

const since = (iso: string | null) => (iso && !Number.isNaN(Date.parse(iso)) ? `Allowed since ${new Date(iso).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" })}` : "Allowed");

/** The IDs listed at `key` (`sites` or `share`) of the active declaration's
 * `frame`, or the string `"*"` for a `share` of any site; none for anything else. */
function frameList(inForce: Record<string, unknown>, key: "sites" | "share"): string[] | "*" {
  const f = inForce.frame;
  const v = f && typeof f === "object" ? (f as Record<string, unknown>)[key] : undefined;
  if (key === "share" && v === "*") return "*";
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
}

/** The claxen `p`'s page frames: those waiting for approval and the approved
 * ones, both of `frame.sites`, so at most 16. */
export function framedIds(p: PermissionsView): string[] {
  const sites = frameList(p.in_force, "sites");
  return [...new Set([...(p.pending?.frames ?? []), ...(sites === "*" ? [] : sites)])];
}

/** The claxen `p`'s `frame.share` names, at most 16, less those it also frames (`framedIds`). */
export function shareIds(p: PermissionsView): string[] {
  const share = frameList(p.in_force, "share"), framed = framedIds(p);
  return share === "*" ? [] : share.filter(id => !framed.includes(id));
}

/** The panel's one line on who may show this clax inside their pages, from
 * the active declaration's `frame.share` (a statement of the page's own
 * declaration, with no control); null when it shares with none. A clax is
 * named by its ID, after its title where `titles` has it (`claxName`). */
export function frameShareLine(p: PermissionsView, titles: ClaxTitles = new Map()): string | null {
  const share = frameList(p.in_force, "share");
  if (share === "*") return "This clax's declaration lets any website show it inside its pages, even while you are signed in to it.";
  if (!share.length) return null;
  return `This clax's declaration lets these claxen show it inside their pages: ${share.map(id => claxName(id, titles)).join(", ")}.`;
}

/** Rows for `p`, the ones waiting for approval first. `comments` is this
 * viewer's state of the page's comments, null where the page has none. A
 * clax the page frames, or waits to frame, is named by its ID, after its
 * title where `framed` has it (`claxName`); the approved row notes those
 * that do not let the page show them. */
export function permissionRows(p: PermissionsView, comments: PermissionState | null, framed: FramedClaxen = { titles: new Map(), closed: new Set() }): PermissionRow[] {
  const { titles } = framed;
  const base = `/api/artifacts/${p.id}`;
  const rows: PermissionRow[] = [];
  if (p.pending) for (const i of pendingItems(p.pending, true, titles)) rows.push({ key: `pending:${i.name}`, label: i.label[0].toUpperCase() + i.label.slice(1), state: "Waiting for approval", revoke: null });

  const hosts = p.net.declared;
  if (hosts.length) {
    const granted = p.net.grants.filter(g => hosts.includes(g.host));
    const label = `${capabilityTitle("net")} (${hostWords(hosts)})`;
    if (p.net.granted) rows.push({ key: "net", label, state: since(granted[0]?.granted_at ?? null), revoke: { method: "DELETE", path: `${base}/net-grants` } });
    else if (granted.length) rows.push({ key: "net", label, state: `Allowed for ${granted.length} of ${hosts.length} hosts`, revoke: { method: "DELETE", path: `${base}/net-grants` } });
    else rows.push({ key: "net", label, state: "Asks on first use", revoke: null });
  }
  if (p.sample.granted) rows.push({ key: "sample", label: capabilityTitle("sample"), state: since(p.sample.granted_at), revoke: { method: "DELETE", path: `${base}/sample-grant` } });
  else if (Object.hasOwn(p.in_force, "sample")) rows.push({ key: "sample", label: capabilityTitle("sample"), state: "Asks on first use", revoke: null });
  for (const g of p.db_read) rows.push({ key: `db:${g.source_id}`, label: `${g.title ?? g.source_id}'s data`, state: since(g.granted_at), revoke: { method: "DELETE", path: `${base}/db-grants/${encodeURIComponent(g.source_id)}` } });
  if (p.approved) {
    for (const name of Object.keys(p.approved.capabilities)) {
      if (name === "net" || name === "sample" || name === "frame") continue;
      rows.push({ key: `approved:${name}`, label: capabilityTitle(name), state: `Approved for v${p.approved.version}`, revoke: { method: "DELETE", path: `${base}/capability-approval/${encodeURIComponent(name)}` } });
    }
    // The claxen it frames: the active `frame.sites`, which holds the approved ones alone.
    const sites = frameList(p.in_force, "sites");
    const note = sites === "*" ? null : closedNote(sites, p.id, framed);
    if (sites !== "*" && sites.length) rows.push({ key: "approved:frame", label: `${capabilityTitle("frame")} (${sites.map(id => claxName(id, titles)).join(", ")})`, state: `Approved for v${p.approved.version}`, revoke: { method: "DELETE", path: `${base}/capability-approval/frame` }, ...(note && { note }) });
  }
  if (comments === "granted") rows.push({ key: "comments", label: "Comments by the page", state: "Allowed on this device", revoke: "local" });
  else if (comments === "prompt") rows.push({ key: "comments", label: "Comments by the page", state: "Asks on first use", revoke: null });
  return rows;
}
