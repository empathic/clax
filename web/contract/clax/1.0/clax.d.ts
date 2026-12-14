/**
 * Clax's runtime contract, root version 1.0 (`clax@1.0`): the `clax`
 * global every page shares.
 *
 *   if (await clax.db.available) {
 *     clax.db.collection("tasks").onSnapshot(render);
 *   } else {
 *     renderWithoutDb(); // design for absence
 *   }
 *
 * A page declares the root version it was written against in its
 * manifest, `clax.json`: `{"contract": "clax@1.0", "capabilities": {"db":
 * {"version": "1.2"}, "room": {}}}`. The root and each capability are
 * versioned apart. This file versions what every page shares: the `clax`
 * global, {@link HostError}, the {@link Capability} members and
 * `assetUrl`. Each capability's own file,
 * `<daemon_url>/_clax/contract/<name>/<major>.<minor>/<name>.d.ts`,
 * versions that capability's namespace alone and registers it on
 * {@link ClaxCapabilityMap}. Served at
 * `<daemon_url>/_clax/contract/clax/1.0/clax.d.ts`.
 *
 * Versions. `<major>.<minor>` means "written against this major, needing
 * at least this minor". Minors only add; a major may break. A
 * capability whose `version` is not declared is at `1.0`, its first
 * version, never the latest: declaring one is needed only to opt into a
 * later version. Publishing refuses a declaration the daemon cannot
 * satisfy (`contract_unsupported`).
 *
 * Structural and present from the first synchronous run: `clax.db`,
 * `clax.user`, `clax.room` and every other capability exist on every
 * view, before any page script runs. A capability does nothing until a
 * member is called or `available` is read. Where this view cannot run
 * it, every asynchronous member rejects a {@link HostError} with code
 * `not_granted`; ask first with `available`.
 */

/**
 * What a refused or failed call rejects with: an `Error` whose `name` is
 * `"HostError"`. Branch on `code`, never on `message`.
 *
 * - `not_granted` (`retryable: false`) — this view may not make this
 *   call. When the capability as a whole cannot run on this view (it is
 *   not served here, not declared, not granted, or its code failed to
 *   load), `available` is `false` and every call rejects `not_granted`.
 *   A capability may also reject `not_granted` for a refusal of one call
 *   while `available` stays `true` (a viewer who declined consent, a
 *   read-only viewer, the owner's refusal); its own file lists those
 *   cases. Calling again in this view does not succeed unless what
 *   refused it changes.
 *
 * Every other code is the capability's own, listed in its file, including
 * the codes of a call that could not reach the daemon or that the daemon
 * failed. `retryable` is `true` when the same call may succeed if made
 * again (a failure on the way), `false` otherwise. Treat a code the page
 * does not know as a failure of that call.
 */
interface HostError extends Error {
  name: "HostError";
  code: string;
  retryable: boolean;
}

/** The members every capability's namespace carries beside its own. */
interface Capability {
  /**
   * Whether this view can run the capability's code: `false` where it is
   * not served, not declared, not granted, or its code failed to load.
   * `user` and `permissions` need no declaration; their `available` can
   * still be `false` (see their files). Permission stays on the calls themselves: a consent
   * prompt, rate limit or policy refusal arrives on a call (often as
   * `not_granted`, see {@link HostError}) and leaves `available`
   * unchanged. It answers for the
   * moment it settles. A change while the page is open (an approval
   * landing, a revocation) replaces it: `available` read after the
   * change answers for the new state, and a promise read before keeps
   * its answer. The page is not reloaded.
   */
  readonly available: Promise<boolean>;
  /**
   * Calls `cb` with each change of {@link available} while the page stays
   * open, with no reload: `cb(true)` once an approval has landed and the
   * capability is ready, `cb(false)` when it is withdrawn or revoked.
   * Every call made after `cb(false)` rejects `not_granted`; calls
   * already in flight finish or fail on their own. Returns a function
   * that stops the calls. Only an approval or a withdrawal of a
   * capability that needs approval reaches an open page this way, and
   * only on the current version; any other change to what is in force
   * reloads the page when something is taken away, and offers Reload
   * when something is added.
   */
  onAvailable(cb: (available: boolean) => void): () => void;
  /**
   * The capability version the page declared, `"<major>.<minor>"` (`"1.0"`
   * when it declares none), not the minor the daemon serves; `null` until
   * {@link available} resolves, and while it is `false`.
   */
  readonly version: string | null;
}

/**
 * Each capability's namespace, by name. A capability's own file registers
 * it with one line, `<name>: <Namespace> & Capability`, by declaration
 * merging.
 */
interface ClaxCapabilityMap {}

/** The `clax` global. */
interface Clax extends Readonly<ClaxCapabilityMap> {
  /** The root contract this page is served under, as `clax@<major>.<minor>`. */
  readonly contract: string;
  /**
   * The URL of this artifact's asset `id` (as `clax.assets.upload`
   * resolved it and `db` keeps it), on this artifact's own site,
   * `<origin>/_clax/blob/<id>`. It resolves from every page and version
   * of the artifact and for every viewer, whether or not `assets` is
   * available. Assets are served per artifact and a page loads only its
   * own. A value that is not an asset ID gives a URL that answers 404.
   */
  assetUrl(id: string): string;
}

declare const clax: Clax;

interface Window {
  readonly clax: Clax;
}
