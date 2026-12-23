/**
 * The `webauthn` capability, version 1.0 — the owner's passkey, for a
 * service on the shell's own origin (its relying party): the shell runs
 * the WebAuthn ceremony at top level, so the page, framed without an
 * origin of its own, never touches a credential. Served to the owner's
 * views only. Declare the path prefixes of the service,
 * `{"webauthn": {"paths": ["/approve/v1/"]}}` (each starts and ends with
 * `/`; at most 8; never Clax's own `/api/`, `/a/` or `/_clax/`). The
 * namespace is `clax.webauthn`; `await clax.webauthn.available` is `false`
 * when undeclared or for another viewer, so render without it first.
 *
 * Call `approve({challenge, assertion})` from the owner's click or key
 * press: without one the shell first asks the owner whether to continue,
 * and reads nothing until they do. It then reads the challenge (`GET
 * challenge`, answering `{ok: true, publicKey: {challenge, rpId?,
 * allowCredentials?, timeout?}, intent: {to, text}, verdict?}`, binary
 * fields base64url; `verdict` is "approve", the default, or "decline"; an
 * answer whose `intent` does not name both, or with another `verdict`, is
 * refused), shows the owner the shell's own dialog naming the page by its
 * address and what is approved or declined (the service's `intent`), and
 * only on Approve (or Decline) asks the passkey (user verification
 * required), then posts the assertion (`POST
 * assertion`, JSON: `{id, rawId, type, response: {clientDataJSON,
 * authenticatorData, signature, userHandle}}`, base64url) and resolves
 * with the service's JSON answer. No approval is kept. After a Cancel,
 * calls without a press are refused until the page is loaded again.
 */
declare namespace ClaxWebAuthn {
  /**
   * Rejection codes of `approve` (as `{code, message}`):
   * - `not_declared`: a path is not under `webauthn.paths`.
   * - `refused`: the service issued no challenge (`message` is its
   *   `reason`) or one that names no recipient or text or has an unknown
   *   `verdict`, or the passkey refused.
   * - `cancelled`: the owner chose Cancel (now, or earlier for a call
   *   without a press), or cancelled the passkey prompt.
   * - `unsupported`: this browser has no passkeys.
   * - `invalid_argument`: a path that is not one of this origin.
   * - `unavailable`: the service could not be reached, or answered no JSON.
   */
  type ErrorCode = "not_declared" | "refused" | "cancelled" | "unsupported" | "invalid_argument" | "unavailable";

  interface Request {
    /** The challenge's path on the shell's origin (`/approve/v1/challenge/<id>`). */
    challenge: string;
    /** Where the assertion is posted (`/approve/v1/assertion/<id>`). */
    assertion: string;
  }

  interface WebAuthn {
    approve(request: Request): Promise<unknown>;
  }
}

interface ClaxCapabilityMap {
  webauthn: ClaxWebAuthn.WebAuthn & Capability;
}
