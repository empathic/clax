/**
 * The `camera` capability, version 1.0 — a photo from the camera or the
 * person's photos, served only in the Clax app (Android; on macOS what
 * the platform allows, else `unavailable`). Declare it
 * (`{"camera": {}}`). The namespace is `clax.camera`;
 * `await clax.camera.available` is `false` in a browser, in the app's
 * draft preview, and when undeclared, so render without it first. The
 * person is asked once per app, on its first call, and the answer (Allow
 * or Don't allow) stands until they revoke it in the app inspector.
 *
 * Every call must come from the person's tap or key press in the page (a
 * click handler), or it rejects `no_gesture`.
 *
 * Binary data travels as base64 strings (`data`).
 */
declare namespace ClaxCamera {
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

  /** A photo, JPEG, downscaled so neither side exceeds 1600 px. */
  interface Photo {
    mime: string;
    data: string;
    width: number;
    height: number;
  }

  interface Camera {
    /** Takes a photo with the camera. */
    take(): Promise<Photo>;
    /** Picks one from the person's photos. */
    pick(): Promise<Photo>;
  }
}

interface ClaxCapabilityMap {
  camera: ClaxCamera.Camera & Capability;
}
