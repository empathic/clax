/**
 * Clax's runtime contract, root version 1.1 (`clax@1.1`): the `clax`
 * global every page shares. It is root 1.0 with {@link Clax.pack} added,
 * which runs a pack of this clax's in the page; a page that calls
 * `clax.pack` declares `clax@1.1`.
 *
 *   if (await clax.db.available) {
 *     clax.db.collection("tasks").onSnapshot(render);
 *   } else {
 *     renderWithoutDb(); // design for absence
 *   }
 *
 * A page declares the root version it was written against in its
 * manifest, `clax.json`: `{"contract": "clax@1.1", "capabilities": {"db":
 * {"version": "1.2"}, "room": {}}}`. The root and each capability are
 * versioned apart. This file versions what every page shares: the `clax`
 * global, {@link HostError}, the {@link Capability} members,
 * `assetUrl` and `pack`. Each capability's own file,
 * `<daemon_url>/_clax/contract/<name>/<major>.<minor>/<name>.d.ts`,
 * versions that capability's namespace alone and registers it on
 * {@link ClaxCapabilityMap}. Served at
 * `<daemon_url>/_clax/contract/clax/1.1/clax.d.ts`; root 1.0's stays served,
 * unchanged, at `<daemon_url>/_clax/contract/clax/1.0/clax.d.ts`.
 *
 * Versions. `<major>.<minor>` means "written against this major, needing
 * at least this minor". Minors only add; a major may break. A page
 * declaring `clax@1.0` is served this minor too, so `clax.pack` is there
 * on it as well; declaring `clax@1.1` is what makes a publish to a Clax
 * that serves only root 1.0 refused (`contract_unsupported`) rather than
 * a page that finds no `pack`. A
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
   * only on the current version; any other change to what is active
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
  /**
   * The pack `name` of this clax (`packs/<name>/`, listed in `clax.json`'s
   * `packs`), as the version this page is carries it: a {@link Pack}, or
   * `null` for a name that is no pack of that version, where the page
   * cannot load its library (the site did not answer, or the page's
   * content policy refuses its own origin's scripts, which the console
   * says), and on a Clax without packs. A pack is part of the clax's
   * source: there is nothing to approve, and every viewer of the page
   * gets it. Loaded on the first call, memoised per name for the page's
   * life (a version published while the page is open is seen on
   * reload); it never rejects.
   */
  pack(name: string): Promise<Pack | null>;
}

/**
 * A pack of this clax, as {@link Clax.pack} resolves it (the Pack API
 * reference, section 7): one async function per operation its library
 * answers, under its name below the surface (`move`, `"columns.list"`),
 * its arguments and result checked against the pack's `surface.d.ts`.
 * The library runs in the page, as this viewer, at the viewer's
 * level under the clax's `db` rules, and reaches only the documents its
 * `needs` names. Its reads are the site's; its writes are one `db` batch
 * a call, pinned to the versions it read and all-or-nothing, never
 * last-writer-wins. Its compute is the viewer's own browser's, and its
 * reads and writes are this viewer's own requests to the site, as their
 * `db` calls are. A call
 * rejects a {@link HostError} whose `code` is a {@link PackErrorCode}, or
 * one the operation declares with `@throws` (`retryable: false`).
 */
interface Pack {
  readonly [operation: string]: (...args: any[]) => Promise<unknown>;
}

/**
 * The `code` of the {@link HostError} a pack's call rejects with, beside
 * the codes its operation declares (`@throws`). A refusal of one batch
 * entry also carries `op` (the entry's index) and `path`.
 *
 * - `conflict` (`retryable: true`): another write landed first on a
 *   document the call read or wrote; nothing of the batch was written.
 *   Calling again reads afresh.
 * - `forbidden`: the library reached past what it may (its `needs`, a
 *   viewer's private documents, a write this viewer may not make).
 * - `invalid_args`: arguments the operation's types refuse.
 * - `invalid_result`: the library answered what the operation's types
 *   refuse, or threw a code it does not declare.
 * - `provider_error`: the library failed (a `TypeError`, a limit of the
 *   call's, a promise it awaited that never settles). For an error it
 *   threw, the message names the file and line of the pack it was thrown
 *   at (`board.move failed at packs/board/rules/wip.js:7: TypeError: …`)
 *   when the browser's stack says.
 * - `unavailable` (`retryable: true`): the site did not answer, and
 *   nothing that may have been written was sent.
 * - `unknown_outcome` (`retryable: false`): the site did not answer
 *   after the call's batch was sent, which may have taken effect; read
 *   before calling again.
 */
type PackErrorCode = "conflict" | "forbidden" | "invalid_args" | "invalid_result" | "provider_error" | "unavailable" | "unknown_outcome";

declare const clax: Clax;

interface Window {
  readonly clax: Clax;
}
