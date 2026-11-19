/**
 * The `location` capability, version 1.0 — where the device is, served
 * only in the Clax app (Android; on macOS what the platform allows, else
 * `unavailable`). Declare it (`{"location": {}}`). The namespace is
 * `clax.location`; `await clax.location.available` is `false` in a
 * browser, in the app's draft preview, and when undeclared, so render
 * without it first. The person is asked once per app, on its first call,
 * and the answer (Allow or Don't allow) stands until they revoke it in
 * the app inspector.
 *
 * Every call must come from the person's tap or key press in the page (a
 * click handler), or it rejects `no_gesture`.
 */
declare namespace ClaxLocation {
  /**
   * Rejection codes of every device call:
   * - `not_granted`: the person did not allow this capability for the
   *   app (or the system permission is off); hide or explain the feature.
   *   Calling again does not ask again.
   * - `cancelled`: the person closed the picker, sheet or camera.
   * - `unavailable`: this device cannot do it (no camera, location off, a
   *   platform without it), or the view has closed.
   * - `bad_request`: arguments of the wrong shape (a bug in the page).
   * - `too_large`: a file over 4 MB (`file.pick`, `share.file`,
   *   `file.save`).
   * - `no_gesture`: called outside the person's tap or key press in the
   *   page; call it from a click handler.
   * - `system_denied` (location): location is off for Clax in the
   *   system's settings (Android's, or the Mac's System Settings) and the
   *   system will not ask again; Clax offers the person Open settings.
   *   Say that location is off for Clax.
   * - `location_off` (location): the device's location is off; Clax
   *   offers Open settings.
   * - `stopped` (`location.watch`): the watch ended because the app left
   *   the screen (or the person stopped it); start it again from a tap.
   * - `dismissed`: the person closed the question without answering;
   *   nothing is kept, and the next call (from a tap) asks again.
   */
  type ErrorCode = "not_granted" | "cancelled" | "unavailable" | "bad_request" | "too_large" | "no_gesture" | "system_denied" | "location_off" | "stopped" | "dismissed";

  /** Where the device is: degrees, and `accuracy` in metres. `precise`
   * is false when the person allowed the app only Approximate location
   * (or the system allows Clax only that): then the position is the centre
   * of an area about 2 km across, `accuracy` is at least 2000, and it
   * stays the same anywhere in that area. */
  interface Position {
    lat: number;
    lon: number;
    accuracy: number;
    precise: boolean;
  }

  interface WatchOptions {
    /** Metres the device moves between updates: 10 when absent, 5 to
     * 10000. */
    minDistance?: number;
    /** Called once when the watch ends without `stop()`: `stopped` (the
     * app left the screen, or the person stopped location; it never
     * starts again by itself), or a refused or failed start
     * (`not_granted`, `system_denied`, `location_off`, `unavailable`,
     * `no_gesture`, `bad_request`). No update follows it. */
    onError?(e: { code: ErrorCode; message: string }): void;
  }

  interface Location {
    /** Where the device is now. */
    current(): Promise<Position>;
    /** Follows the device while the app is on screen: `onUpdate` gets a
     * position at once, then at most once a second and once per
     * `minDistance`. An approximate one reports a new area only after
     * the device has stayed well inside it for minutes, at most every
     * 10 minutes. Call it from a click handler: one tap starts one
     * location call, and after a watch ends a new tap is needed. At
     * most 4 at once. Clax shows a location pill while it runs. Returns
     * `stop`. */
    watch(onUpdate: (p: Position) => void, opts?: WatchOptions): () => void;
  }
}

interface ClaxCapabilityMap {
  location: ClaxLocation.Location & Capability;
}
