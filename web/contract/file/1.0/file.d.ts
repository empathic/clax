/**
 * The `file` capability, version 1.0 — the system's file picker and
 * save dialog, served only in the Clax app (Android; on macOS what the
 * platform allows, else `unavailable`). Declare it (`{"file": {}}`). The
 * namespace is `clax.file`; `await clax.file.available` is `false` in a
 * browser, in the app's draft preview, and when undeclared, so render
 * without it first. The person is asked once per app, on its first call,
 * and the answer (Allow or Don't allow) stands until they revoke it in
 * the app inspector.
 *
 * Every call must come from the person's tap or key press in the page (a
 * click handler), or it rejects `no_gesture`.
 *
 * Binary data travels as base64 strings (`data`), at most 4 MB a file.
 */
declare namespace ClaxFile {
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

  /** A file's bytes, as base64. */
  interface FileData {
    name: string;
    mime: string;
    data: string;
  }

  /** The `file` capability. */
  interface FilePicker {
    /** One file the person picks; `accept` is a list of extensions
     * (`["csv", "json"]`) or MIME types (`["image/*"]`). */
    pick(opts?: { accept?: string[] }): Promise<FileData>;
    /** Lets the person save `f` where they choose. */
    save(f: FileData): Promise<{ saved: boolean }>;
  }
}

interface ClaxCapabilityMap {
  file: ClaxFile.FilePicker & Capability;
}
