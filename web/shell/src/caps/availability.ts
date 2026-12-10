// Which capabilities a view serves (the Availability table of the phase 4 plan,
// spec §9): the declared ones, where `declared` is the declaration in force
// (the daemon's `capabilities_in_force`: a name awaiting approval is absent),
// `permissions` and `user` always (user.d.ts: its universal members need no
// declaration), `assets` only to the owner shell;
// `room` when declared; `sample` to the owner shell, when declared and the
// daemon has a provider; the device capabilities (`notify`, `share`, `file`,
// `camera`, `location`), `apps`, and `edit_apps` when declared and the
// Clax app hosts the view (device-link.ts); `home` when declared, the Clax
// app hosts the view and
// the app says this view is its home app (`home.available`); `net` to the
// owner shell when declared; `shell` to the owner shell and editors (the
// viewer's `may_edit`) when declared; `site` (no
// capability a page declares: the relay of a page's own site API calls)
// where the Clax app hosts the view; claude.ai's `files` and `mcp` never.

export type Declared = Record<string, Record<string, unknown> | undefined>;

/** The declarable capabilities this runtime serves, in the order `permissions.state()` lists them. */
/** What this daemon serves beyond the declaration: `sample` needs a provider
 * (`GET /api/artifacts/<aid>/sample`), asked when the page names it.
 * `edits`: the viewer may edit the artifact (the daemon's `may_edit`). */
export type Served = { sample?: boolean; device?: boolean; home?: boolean; site?: boolean; edits?: boolean };

export const CAPABILITIES = ["artifact", "db", "downloads", "user", "comments", "assets", "room", "sample"] as const;

/** Capabilities served only when the Clax app hosts the view (`deviceLink`). */
export const APP_CAPS = ["notify", "share", "file", "camera", "location", "apps", "edit_apps"] as const;

const declares = (name: string, declared: Declared) =>
  Object.hasOwn(declared, name) || (name === "artifact" && Object.hasOwn(declared, "self"));

/** Whether `use(name)` resolves a namespace for this view; `owner` is the shell holding the token. */
export function isAvailable(name: string, declared: Declared, owner: boolean, served: Served = {}): boolean {
  // user.d.ts: isOwner, canEdit, can, and me need no declaration.
  if (name === "permissions" || name === "user") return true;
  // Not a capability a page declares: the relay of its own site's API calls (site.ts).
  if (name === "site") return served.site === true;
  if (!declares(name, declared)) return false;
  switch (name) {
    case "artifact": case "db": case "downloads": case "comments": case "room": return true;
    // The owner's views only: `assets` and `net` require the owner shell.
    case "assets": case "net": return owner;
    // The owner's browser only: the key is the owner's, and a LAN viewer cannot spend it.
    case "sample": return owner && served.sample === true;
    // Declaring it grants nothing: the app serves it to its home app only.
    case "home": return served.home === true;
    // The owner's and editors' views: a reader's tour has no Fork or Publish to point at.
    case "shell": return owner || served.edits === true;
    default: return (APP_CAPS as readonly string[]).includes(name) && served.device === true;
  }
}

/** Whether a capability asks the viewer before its first write. */
export function consentGated(name: string, declared: Declared): boolean {
  return name === "sample" || (name === "comments" && declared.comments?.composer_only !== true);
}

/** The declared object for `name` (`artifact` falls back to `self`), `{}` when declared without one. */
export function declaredConfig(name: string, declared: Declared): Record<string, unknown> {
  return declared[name] ?? (name === "artifact" ? declared.self : undefined) ?? {};
}
