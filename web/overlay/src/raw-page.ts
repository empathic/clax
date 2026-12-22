// Reporting from a Clax page opened at its own address (a trusted host's
// `/_clax/frame/<id>`), where no shell frames it. The page is sandboxed: its
// origin is opaque, so it holds no session, no queue can list it, and there
// is no parent to relay through (page-relay.ts). Its Report is a link to
// Clax's own report page (`/report/<id>`, web/shell/src/raw-report/), which
// opens in a tab of its own, outside the sandbox and with no opener.
//
// The link names only what is on show: the artifact, the version and the
// file, from the bridge tag Clax put in the page. The report page trusts none
// of it: it reads the title and the queue from Clax, takes no text from here,
// and files only when the person presses Send there.

/** What a raw page shows. */
export interface RawPage {
  artifact: string;
  version: string;
  /** The page's file, such as `index.html`. */
  file: string;
}

/** What `doc` shows when it is a page of `instance` opened at its own address; null in a frame, or for any other page. */
export function rawPageOf(win: Window, instance: string): RawPage | null {
  if (win.parent !== win) return null;
  const own = new URL(instance).origin;
  for (const tag of win.document.querySelectorAll<HTMLScriptElement>("script[data-artifact][data-version]")) {
    if (!tag.src.startsWith(`${own}/_clax/bridge.js`)) continue;
    return { artifact: tag.dataset.artifact!, version: tag.dataset.version!, file: tag.dataset.file || "index.html" };
  }
  return null;
}

/** Clax's report page about `p`. */
export function reportPageUrl(instance: string, p: RawPage): string {
  const u = new URL(`/report/${encodeURIComponent(p.artifact)}`, instance);
  u.searchParams.set("v", p.version);
  if (p.file !== "index.html") u.searchParams.set("file", p.file);
  return u.href;
}

const CSS = `
:host { all: initial; position: fixed; right: 16px; bottom: 16px; z-index: 2147483000; }
a { display: inline-block; box-sizing: border-box; min-height: 32px; padding: 7px 14px; border-radius: 999px; border: 1px solid #1a1a1a;
  background: #1a1a1a; color: #fff; font: 500 14px/1.15 system-ui, sans-serif; text-decoration: none; box-shadow: 0 0 0 1px #fff, 0 4px 14px rgb(0 0 0 / .25); }
a:hover { background: #333; }
a:focus-visible { outline: 3px solid #1a1a1a; outline-offset: 3px; }
@media print { :host { display: none; } }
`;

/** Puts the Report link on the page (unseen when `shown` is false: a key or
 * a target still follows it). A real link, so a click, Enter and a screen
 * reader's press all open the tab and no pop-up blocker is in the way. */
export function mountReportLink(doc: Document, href: string, shown: boolean): { open(): void; remove(): void } {
  // The overlay's own element (bridge/src/anchor.ts OVERLAY_TAG, not imported: the loader stays small).
  const host = doc.createElement("feedback-overlay");
  const root = host.attachShadow({ mode: "open" });
  const style = doc.createElement("style");
  style.textContent = CSS;
  const a = doc.createElement("a");
  a.href = href;
  a.target = "_blank";
  a.rel = "noopener noreferrer";
  a.textContent = "Report";
  a.setAttribute("aria-label", "Report (opens a new tab)");
  host.hidden = !shown;
  if (!shown) host.style.display = "none";
  root.append(style, a);
  doc.documentElement.append(host);
  return { open: () => a.click(), remove: () => host.remove() };
}
