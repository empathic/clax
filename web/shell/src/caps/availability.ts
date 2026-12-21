// Which capabilities a view serves (the Availability table of the phase 4 plan,
// spec §9): the declared ones, where `declared` is the declaration in force
// (the daemon's `capabilities_in_force`: a name awaiting approval is absent),
// `permissions` and `user` always (user.d.ts: its universal members need no
// declaration), `assets` only to the owner shell;
// `room` when declared; `sample` to the owner shell, when declared and the
// daemon has a provider; the device capabilities (`notify`, `share`, `file`,
// `camera`, `location`) when declared and the Clax app hosts the view
// (device-link.ts); `home` when declared, the Clax app hosts the view and
// the app says this view is its home app (`home.available`); `net` to the
// owner shell when declared; `shell` to the owner shell and editors (the
// viewer's `may_edit`) when declared; `webauthn` to the owner shell when
// declared; `site` (no capability a page declares: the relay of a page's
// own site API calls) where the Clax app hosts the view; `reporter` (not
// declared either: a frame on a path's report calls) where the shell frames
// on a path; claude.ai's
// `files` and `mcp` never.

export type Declared = Record<string, Record<string, unknown> | undefined>;

/** The declarable capabilities this runtime serves, in the order `permissions.state()` lists them. */
/** What this daemon serves beyond the declaration: `sample` needs a provider
 * (`GET /api/artifacts/<aid>/sample`), asked when the page names it.
 * `edits`: the viewer may edit the artifact (the daemon's `may_edit`). */
export type Served = { sample?: boolean; device?: boolean; home?: boolean; site?: boolean; reporter?: boolean; edits?: boolean };

export const CAPABILITIES = ["artifact", "db", "downloads", "user", "comments", "assets", "room", "sample"] as const;

const declares = (name: string, declared: Declared) =>
  Object.prototype.hasOwnProperty.call(declared, name) || (name === "artifact" && Object.prototype.hasOwnProperty.call(declared, "self"));

/** Whether `use(name)` resolves a namespace for this view; `owner` is the shell holding the token. */
export function isAvailable(name: string, declared: Declared, owner: boolean, served: Served = {}): boolean {
  switch (name) {
    case "permissions": return true;
    case "user": return true; // user.d.ts: isOwner, canEdit, can, and me need no declaration
    case "artifact": case "db": case "downloads": case "comments": return declares(name, declared);
    case "room": return declares(name, declared);
    case "assets": return owner && declares(name, declared);
    // The owner's browser only: the key is the owner's, and a LAN viewer cannot spend it.
    case "sample": return owner && declares(name, declared) && served.sample === true;
    case "notify": case "share": case "file": case "camera": case "location": return declares(name, declared) && served.device === true;
    // Declaring it grants nothing: the app serves it to its home app only.
    case "home": return declares(name, declared) && served.home === true;
    // The owner's views only: the fetch route takes the token (net.ts).
    case "net": return owner && declares(name, declared);
    // The owner's and editors' views: a reader's tour has no Fork or Publish to point at.
    case "shell": return (owner || served.edits === true) && declares(name, declared);
    // The owner's views only: the passkeys are the owner's (webauthn.ts).
    case "webauthn": return owner && declares(name, declared);
    // Not a capability a page declares: the relay of its own site's API
    // calls, which the Clax app's shell alone makes (site.ts).
    case "site": return served.site === true;
    // Not declared either: a frame on a path's report calls, which only a
    // shell framing on a path relays (reporter.ts); the queue's origins
    // decide what it may file.
    case "reporter": return served.reporter === true;
    default: return false;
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
