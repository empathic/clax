// The `webauthn` capability's shell side, in the owner's shell only: a
// page's `webauthn.approve({challenge, assertion})` asks the owner's passkey
// for a challenge a service on the shell's own origin issues, without the
// framed page ever touching a credential. The frame stays sandboxed (its
// origin is opaque, where WebAuthn cannot run); the shell runs the ceremony
// at top level, on its own origin, which is the passkeys' relying party.
//
// - `challenge` and `assertion` are paths on the shell's origin, each under
//   a prefix the page declares (`capabilities.webauthn.paths`); anything else
//   is refused before any request.
// - The challenge is read after the owner acts. Their gesture in the page is
//   enough (`frameGesture`, gesture.ts, judged as the call arrives). Without
//   one the shell first shows a dialog of its own, and reads the challenge
//   only on Continue. It does not refuse there: a press by an assistive
//   technology may not count as a gesture in the page. Once that dialog is
//   answered with anything but Continue, every later call without a gesture
//   is refused with no dialog until the frame's page greets again. Such
//   calls ask one after another, so one waiting is refused too.
// - The shell reads the challenge (`GET`, `{ok, publicKey, intent, verdict?}`)
//   and shows the owner its own dialog, naming what is approved or declined
//   (the challenge's `intent`, `{to, text}`, and `verdict`, "approve" when
//   absent; a challenge that does not name both, or whose verdict is another
//   word, is refused, with no dialog). Only on Approve (or Decline) does it
//   run `navigator.credentials.get` (user verification required), then post
//   the assertion (`POST`, JSON) and answer the page with the service's answer.
//   So neither dialog's button grants anything by itself, and both take a
//   key's or an assistive technology's press (`passkeyAfter`).
// - No approval is kept: every call asks. Both dialogs name the page by its
//   address; the one thing of the page's own in them is its title, shown as
//   what the page calls itself.
// This module is a lazy chunk (registry.ts), loaded on the page's first call.
import { CapError } from "./errors";
import { frameGesture } from "./gesture";
import type { HandlerFactory } from "./host";

/** The codes a page may see from `webauthn.approve` (clax-extensions.d.ts `WebAuthn.ErrorCode`). */
export type WebAuthnCode = "invalid_argument" | "not_declared" | "refused" | "cancelled" | "unsupported" | "unavailable";

/** The path prefixes the page's declaration lists (each starts and ends with `/`). */
export function declaredPaths(declared: Record<string, Record<string, unknown> | undefined>): string[] {
  const paths = declared.webauthn?.paths;
  return Array.isArray(paths) ? paths.filter((p): p is string => typeof p === "string" && p.startsWith("/") && p.endsWith("/")) : [];
}

/** `p` as a path of this origin under one of `prefixes`, or why not. */
export function checkPath(p: unknown, prefixes: string[], what: string): string {
  if (typeof p !== "string" || !p.startsWith("/") || p.startsWith("//")) throw new CapError("invalid_argument", `${what} is a path on this origin, starting with /`);
  let u: URL;
  try {
    u = new URL(p, location.origin);
  } catch {
    throw new CapError("invalid_argument", `${what} is not a path`);
  }
  // The resolved path, so `..` cannot climb out of a declared prefix.
  if (u.origin !== location.origin || !prefixes.some(x => u.pathname.startsWith(x))) {
    throw new CapError("not_declared", `this app does not declare ${u.pathname} (capabilities.webauthn.paths)`);
  }
  return u.pathname + u.search;
}

const dec = (s: string): ArrayBuffer => {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
  const u = new Uint8Array(b.length);
  for (let i = 0; i < b.length; i++) u[i] = b.charCodeAt(i);
  return u.buffer;
};
const enc = (buf: ArrayBuffer): string => {
  let s = "";
  for (const c of new Uint8Array(buf)) s += String.fromCharCode(c);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
};

type Challenge = {
  ok?: unknown; reason?: unknown;
  publicKey?: { challenge?: unknown; rpId?: unknown; timeout?: unknown; allowCredentials?: { id?: unknown }[] };
  intent?: { to?: unknown; text?: unknown };
  verdict?: unknown;
};

async function json(res: Response): Promise<unknown> {
  try {
    return await res.json();
  } catch {
    throw new CapError("unavailable", `the service answered ${res.status}, not JSON`);
  }
}

type Intent = { to: string; text: string };

/** Who the challenge is for and what it says, or null when it does not name both. */
export function intentOf(c: Challenge): Intent | null {
  const { to, text } = c.intent ?? {};
  return typeof to === "string" && typeof text === "string" && to.trim() !== "" && text.trim() !== "" ? { to, text } : null;
}

type Verdict = "approve" | "decline";

/** What the service says its challenge does: approve when it does not say, null for a word this shell does not know. */
export function verdictOf(c: Challenge): Verdict | null {
  if (c.verdict === undefined || c.verdict === "approve") return "approve";
  return c.verdict === "decline" ? "decline" : null;
}

/** The longest part of a page's title a dialog shows, in characters. */
const TITLE_MAX = 80;

/**
 * The page as a dialog names it: its address, then its title, said to be the
 * page's own word for itself. The title goes on one line, with no quote mark
 * or control character of its own, so it ends where the dialog's quotes do.
 */
export function pageName(aid: string, title: string | null): string {
  const line = (title ?? "").replace(/[\p{Cc}\p{Cf}\s]+/gu, " ").replace(/["„″〝〞＂\p{Pi}\p{Pf}]/gu, "'").trim();
  if (line === "") return `The page /a/${aid}`;
  const chars = [...line];
  const shown = chars.length > TITLE_MAX ? `${chars.slice(0, TITLE_MAX).join("")}…` : line;
  return `The page /a/${aid}, which calls itself “${shown}”,`;
}

/** What the dialog says is approved or declined, in the service's words; `page` is `pageName`'s. */
export function dialogBody(page: string, verdict: Verdict, { to, text }: Intent): string {
  const what = verdict === "decline" ? "decline this message to" : "approve sending this to";
  return `${page} asks you to ${what} ${to}:\n\n${text}`;
}

export const webauthnHandler: HandlerFactory = env => {
  const paths = declaredPaths(env.declared);
  let disposed = false;
  // The document in the frame: whether the owner did not choose Continue in
  // it, and its latest ask without a gesture, which the next one waits for.
  let shown = { refused: false, asked: Promise.resolve() };

  /** Whether the owner chooses Continue, for a call without a gesture. */
  function continues(): Promise<boolean> {
    const doc = shown;
    const ask = doc.asked.then(async () => {
      if (doc.refused || doc !== shown || disposed) return false;
      const go = await env.prompt({
        kind: "capability", title: "See a request to approve or decline?",
        body: `${pageName(env.aid, await title())} wants to ask for your passkey on ${location.host}. Continue shows whether it is to approve or to decline, who it is for and what it says. Nothing is approved or declined yet.`,
        allow: "Continue", deny: "Cancel", passkeyAfter: true,
      });
      if (go !== "allow") doc.refused = true;
      return go === "allow";
    });
    doc.asked = ask.then(() => {}, () => {});
    return ask;
  }

  async function title(): Promise<string | null> {
    try {
      const r = await fetch(`/api/artifacts/${env.aid}`, { headers: { authorization: `Bearer ${env.token ?? ""}` } });
      const j = (await r.json()) as { artifact?: { title?: unknown } };
      return typeof j.artifact?.title === "string" ? j.artifact.title : null;
    } catch {
      return null;
    }
  }

  async function approve(arg: unknown, gesture: boolean): Promise<unknown> {
    if (env.token === null) throw new CapError("not_declared", "webauthn is the owner's only");
    const a = (arg !== null && typeof arg === "object" ? arg : {}) as Record<string, unknown>;
    const challenge = checkPath(a.challenge, paths, "challenge");
    const assertion = checkPath(a.assertion, paths, "assertion");
    if (typeof navigator.credentials?.get !== "function") throw new CapError("unsupported", "this browser has no passkeys");
    if (!gesture) {
      if (!(await continues())) throw new CapError("cancelled", "the owner did not continue");
      if (disposed) throw new CapError("unavailable", "this view has closed");
    }
    let c: Challenge;
    try {
      c = (await json(await fetch(challenge, { cache: "no-store" }))) as Challenge;
    } catch (e) {
      throw e instanceof CapError ? e : new CapError("unavailable", "the challenge could not be read");
    }
    const pk = c.publicKey;
    if (c.ok !== true || !pk || typeof pk.challenge !== "string") {
      throw new CapError("refused", typeof c.reason === "string" ? c.reason : "the service issued no challenge");
    }
    const intent = intentOf(c);
    if (!intent) throw new CapError("refused", "the challenge does not say who it is for and what it says");
    const verdict = verdictOf(c);
    if (!verdict) throw new CapError("refused", "the challenge is neither to approve nor to decline");
    if (disposed) throw new CapError("unavailable", "this view has closed");
    const word = verdict === "decline" ? "Decline" : "Approve";
    const answer = await env.prompt({ kind: "capability", title: `${word} with your passkey?`, body: dialogBody(pageName(env.aid, await title()), verdict, intent), allow: word, deny: "Cancel", passkeyAfter: true });
    if (answer !== "allow") throw new CapError("cancelled", `the owner did not ${verdict}`);
    let cred: PublicKeyCredential;
    try {
      cred = (await navigator.credentials.get({
        publicKey: {
          challenge: dec(pk.challenge),
          ...(typeof pk.rpId === "string" ? { rpId: pk.rpId } : {}),
          allowCredentials: (pk.allowCredentials ?? []).filter(x => typeof x.id === "string").map(x => ({ type: "public-key" as const, id: dec(x.id as string) })),
          userVerification: "required",
          ...(typeof pk.timeout === "number" ? { timeout: pk.timeout } : {}),
        },
      })) as PublicKeyCredential;
    } catch (e) {
      if (e instanceof DOMException && e.name === "NotAllowedError") throw new CapError("cancelled", "the passkey prompt was cancelled or timed out");
      throw new CapError("refused", e instanceof Error ? e.message : String(e));
    }
    const r = cred.response as AuthenticatorAssertionResponse;
    const body = {
      id: cred.id, rawId: enc(cred.rawId), type: cred.type,
      response: { clientDataJSON: enc(r.clientDataJSON), authenticatorData: enc(r.authenticatorData), signature: enc(r.signature), userHandle: r.userHandle ? enc(r.userHandle) : null },
    };
    let res: Response;
    try {
      // The service logs which page an approval came from by its Referer: the shell's path alone (no query, no fragment), and only to
      // this origin, though the shell's own documents send none.
      res = await fetch(assertion, { method: "POST", cache: "no-store", headers: { "content-type": "application/json" }, body: JSON.stringify(body), referrer: location.origin + location.pathname, referrerPolicy: "same-origin" });
    } catch {
      throw new CapError("unavailable", "the assertion could not be sent");
    }
    return json(res);
  }

  return {
    async call(method, args, gesture) {
      if (method === "approve") return approve(args[0], gesture?.composer ?? frameGesture());
      throw new CapError("capability_removed", `webauthn.${method} is not part of this runtime`);
    },
    // A new document may ask once more.
    reset() { shown = { refused: false, asked: Promise.resolve() }; },
    dispose() { disposed = true; },
  };
};
