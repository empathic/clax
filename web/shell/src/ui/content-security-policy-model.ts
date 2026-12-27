// The Content Security Policy setting's words (spec
// 2026-11-15-site-own-content-policy): its button's two labels, the
// explanation shown before `unrestricted` is sent, and the line an artifact
// served unrestricted shows; and the words of the notice the artifact page shows when Clax's
// lockdown blocked the page from other sites (`view/blocked.ts`). One
// wording wherever the setting sits: the hosted Share dialog and the
// Permissions panel. Pure: the components render it.
import type { Refused } from "../view/blocked";

/** The setting's button while the clax is `self`: it opens the explanation. */
export const CSP_UNRESTRICT = "Serve without Clax's Content Security Policy…";
/** The setting's button while the clax is `unrestricted`: it sends `self`. */
export const CSP_RESTORE = "Restore Clax's Content Security Policy";
export const CSP_EXPLAIN = "Clax then sends no Content-Security-Policy holding its pages to their own site: they may load code from, and send anything they can read to, any site. So may every later version, whoever publishes it: you, an editor, or an agent of either. Turn this on for a clax you trust as a website.";
export const CSP_NOTE = "Served without Clax's Content Security Policy: its pages load and send where they choose.";
/** The Permissions panel's heading over the setting. */
export const CSP_HEADING = "Content Security Policy";
/** What the Permissions panel says under the setting while it is `self`. */
export const SELF_NOTE = "Held to its own site: its pages load and connect to it alone.";

/** How many origins the notice names before it says how many more. */
export const NAMED_MAX = 3;

/** What the blocked notice is worded by: whether this viewer may change the
 * setting and approve (`admin`); whether the clax is served `unrestricted`
 * since; the clax's `id` and its site's origin (`site`); the shell's own
 * origin (`shell`); and the claxen it may frame (`active`) and the ones that
 * wait for this viewer's approval (`waiting`), by ID. */
export type BlockedView = {
  admin: boolean; unrestricted: boolean; id: string; site: string; shell: string;
  active: readonly string[]; waiting: readonly string[];
};
/** What the notice's buttons do, in order: open the approval, reload the
 * page, open the Permissions panel at the setting. */
export type BlockedAction = "review" | "reload" | "permissions";
export type BlockedWords = { lines: { text: string; sites: string | null }[]; actions: BlockedAction[] };

/** The frame of a Clax address `origin` stands for: `"shell"` for Clax's own
 * pages (on this machine under either loopback name), the ID of another clax
 * for its site, null for any other site. */
function claxFramed(origin: string, v: BlockedView): string | null {
  if (origin === v.shell) return "shell";
  let at: URL, own: URL;
  try { at = new URL(origin); own = new URL(v.site); } catch { return null; }
  if (at.protocol !== own.protocol || !own.host.startsWith(`${v.id}.`)) return null;
  const domain = own.host.slice(v.id.length + 1);
  if (own.hostname.endsWith(".localhost") && (at.host === domain || at.host === domain.replace("localhost", "127.0.0.1"))) return "shell";
  // A clax's ID (crates/clax-core/src/ids.rs), as the one label before the site domain.
  const id = /^[0-9a-hjkmnp-tv-z]{12}(?=\.)/.exec(at.host)?.[0];
  return id && id !== v.id && at.host === `${id}.${domain}` ? id : null;
}

/** The first `NAMED_MAX` of `names`, and how many more. */
const named = (names: readonly string[]) => names.slice(0, NAMED_MAX).join(", ") + (names.length > NAMED_MAX ? `, and ${names.length - NAMED_MAX} more` : "");

/** The blocked notice's words and buttons for `refused` (distinct, as the
 * page reported them); null when there is nothing to say to this viewer.
 *
 * A refused frame of another clax, or of a Clax address, is said apart from
 * the other sites, for its remedy is `frame.sites` and never the setting: a
 * clax that waits is approved, one approved since shows after a reload, and
 * one not declared, or framed at Clax's own address, is for the agent that
 * made the page. What the viewer can act on comes first. Anyone but an
 * administrator gets one line that names no site and no setting.
 *
 * Once the clax is `unrestricted` its pages load every site after a reload,
 * other claxen's included, but never a Clax address, which no page frames
 * (an administrator is told; anyone else sees nothing then). */
export function blockedNotice(refused: readonly Refused[], v: BlockedView): BlockedWords | null {
  const shell: string[] = [], waiting: string[] = [], active: string[] = [], undeclared: string[] = [], other: string[] = [];
  for (const { origin, frame } of refused) {
    const clax = frame ? claxFramed(origin, v) : null;
    if (clax === "shell") shell.push(origin);
    else if (!clax || v.unrestricted) { if (!other.includes(origin)) other.push(origin); }
    else (v.active.includes(clax) ? active : v.waiting.includes(clax) ? waiting : undeclared).push(clax);
  }
  const lines: BlockedWords["lines"] = [], actions: BlockedAction[] = [];
  const say = (names: string[], text: string, action?: BlockedAction) => {
    if (!names.length) return;
    lines.push({ text, sites: named(names) });
    if (action) actions.push(action);
  };
  if (!v.admin) {
    const framed = waiting.length || undeclared.length ? "show another clax" : shell.length ? "show a Clax address in a frame" : null;
    if (v.unrestricted || (!framed && !other.length)) return null;
    const text = !framed ? "This page tried to load from other sites, and Clax blocked it."
      : other.length ? `This page tried to ${framed} and to load from other sites, and Clax blocked both.`
        : `This page tried to ${framed}, and Clax blocked it.`;
    return { lines: [{ text, sites: null }], actions };
  }
  const claxen = (l: string[]) => (l.length === 1 ? "another clax" : `${l.length} other claxen`);
  const one = (l: string[], a: string, b: string) => (l.length === 1 ? a : b);
  say(waiting, `This clax tried to show ${claxen(waiting)}, which ${one(waiting, "waits for your approval. Review it to let it show.", "wait for your approval. Review them to let them show.")}`, "review");
  say(active, `This clax may now show ${claxen(active)}. Reload to show ${one(active, "it", "them")}.`, "reload");
  if (v.unrestricted) say(other, "This clax is now served without Clax's Content Security Policy. Reload to let it reach these sites.", "reload");
  else say(other, `This clax tried to reach ${other.length === 1 ? "another site" : `${other.length} other sites`}, and Clax blocked it.`, "permissions");
  say(undeclared, `This clax tried to show ${claxen(undeclared)}, and Clax blocked it. The page must declare ${one(undeclared, "that clax by its ID", "each of them by its ID")} (frame.sites): ask the agent that made the page to do that.`);
  say(shell, "This clax tried to show a Clax address in a frame, and Clax blocked it. A clax shows another clax at that clax's own site, and declares it (frame.sites): ask the agent that made the page to fix this.");
  return lines.length ? { lines, actions } : null;
}
