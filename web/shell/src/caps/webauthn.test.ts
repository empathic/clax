import { afterEach, describe, expect, it, vi } from "vitest";
import type { CapEnv, Handler } from "./host";
import { checkPath, declaredPaths, dialogBody, pageName, verdictOf, webauthnHandler } from "./webauthn";

const AID = "7q3k9mzx2b4t";
const declared = { webauthn: { paths: ["/approve/v1/"] } };
const b64u = (s: string) => btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const buf = (s: string) => new TextEncoder().encode(s).buffer;

// oxlint-disable-next-line clax-timing/literal-timeout -- the WebAuthn options' own `timeout` field, data the service sends and the test passes on: no wait of the test's
const challenge = { ok: true, publicKey: { challenge: b64u("chal"), rpId: location.hostname, allowCredentials: [{ id: b64u("cred") }], timeout: 60000 }, intent: { to: "reviewer", text: "Ship it" } };

function env(prompt: CapEnv["prompt"], token: string | null = "tk"): CapEnv {
  return { aid: AID, token, declared, prompt } as unknown as CapEnv;
}

/** fetch answering the artifact, the challenge and the assertion; the requests made. */
function routes(answers: { challenge?: unknown; assertion?: unknown } = {}) {
  const seen: { url: string; init?: RequestInit }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    seen.push({ url, init });
    if (url === `/api/artifacts/${AID}`) return new Response(JSON.stringify({ artifact: { title: "Fleet" } }));
    if (url.startsWith("/approve/v1/challenge/")) return new Response(JSON.stringify(answers.challenge ?? challenge));
    if (url.startsWith("/approve/v1/assertion/")) return new Response(JSON.stringify(answers.assertion ?? { ok: true, message: "sent" }));
    return new Response("{}", { status: 404 });
  }));
  return seen;
}

function credentials(get: () => Promise<unknown>) {
  Object.defineProperty(navigator, "credentials", { value: { get: vi.fn(get) }, configurable: true });
  return (navigator.credentials as unknown as { get: ReturnType<typeof vi.fn> }).get;
}

const assertionCred = () => Promise.resolve({
  id: "cred", rawId: buf("cred"), type: "public-key",
  response: { clientDataJSON: buf("cd"), authenticatorData: buf("ad"), signature: buf("sig"), userHandle: null },
});

const req = { challenge: "/approve/v1/challenge/i1", assertion: "/approve/v1/assertion/i1" };
/** The page as both dialogs name it. */
const named = `The page /a/${AID}, which calls itself “Fleet”,`;
/** The call came from the owner's click in the page. */
const pressed = { composer: true };

describe("webauthn in the shell", () => {
  afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it("reads only declared prefixes, and paths of this origin under them", () => {
    expect(declaredPaths({ webauthn: { paths: ["/approve/v1/", "nope", 7] } })).toEqual(["/approve/v1/"]);
    expect(declaredPaths({})).toEqual([]);
    expect(checkPath("/approve/v1/challenge/x?y=1", ["/approve/v1/"], "challenge")).toBe("/approve/v1/challenge/x?y=1");
    for (const [p, code] of [["/approve/v1/../../api/token", "not_declared"], ["/api/token", "not_declared"], ["//evil.example/approve/v1/", "invalid_argument"], ["https://evil.example/approve/v1/x", "invalid_argument"], [7, "invalid_argument"]] as const) {
      expect(() => checkPath(p, ["/approve/v1/"], "challenge")).toThrow(expect.objectContaining({ code }));
    }
  });

  it("names the page by its address and the service's intent in the dialog", () => {
    expect(dialogBody(pageName(AID, "Fleet"), "approve", challenge.intent)).toBe(`${named} asks you to approve sending this to reviewer:\n\nShip it`);
    expect(dialogBody(pageName(AID, null), "decline", challenge.intent)).toBe(`The page /a/${AID} asks you to decline this message to reviewer:\n\nShip it`);
  });

  it("shows the page's title as its own word for itself, on one line inside the dialog's quotes", () => {
    expect(pageName(AID, "Fleet")).toBe(named);
    for (const blank of [null, "", " \n\u200b"]) expect(pageName(AID, blank)).toBe(`The page /a/${AID}`);
    expect(pageName(AID, "A”, on\n\n\u202e“B” \"C\"")).toBe(`The page /a/${AID}, which calls itself “A', on 'B' 'C'”,`);
    expect(pageName(AID, "é".repeat(80))).toBe(`The page /a/${AID}, which calls itself “${"é".repeat(80)}”,`);
    expect(pageName(AID, "é".repeat(81))).toBe(`The page /a/${AID}, which calls itself “${"é".repeat(80)}…”,`);
  });

  it("refuses a challenge that does not say who it is for and what it says, with no dialog and no passkey", async () => {
    const get = credentials(assertionCred);
    const prompt = vi.fn(async () => "allow" as const);
    const h = webauthnHandler(env(prompt), null as never);
    for (const intent of [undefined, null, {}, { to: "reviewer" }, { text: "Ship it" }, { to: " ", text: "Ship it" }, { to: "reviewer", text: "\n" }, { to: 7, text: "Ship it" }]) {
      const seen = routes({ challenge: { ...challenge, intent } });
      await expect(h.call("approve", [req], pressed)).rejects.toMatchObject({ code: "refused" });
      expect(seen.map(s => s.url)).toEqual([req.challenge]);
    }
    expect(prompt).not.toHaveBeenCalled();
    expect(get).not.toHaveBeenCalled();
  });

  it("asks the service nothing without the owner's gesture until they choose Continue", async () => {
    const seen = routes();
    const get = credentials(assertionCred);
    const asked: { title: string; body: string }[] = [];
    let answer: "allow" | "deny" = "deny";
    const h = webauthnHandler(env(async p => {
      asked.push(p as { title: string; body: string });
      // The first dialog comes before the challenge is read.
      if (asked.length === 1) expect(seen.map(s => s.url)).not.toContain(req.challenge);
      return answer;
    }), null as never);
    await expect(h.call("approve", [req], { composer: false })).rejects.toMatchObject({ code: "cancelled" });
    expect(asked.map(p => p.title)).toEqual(["See a request to approve or decline?"]);
    expect(asked[0].body).toContain(`${named} wants to ask for your passkey on ${location.host}.`);
    expect(asked[0].body).toContain("whether it is to approve or to decline");
    expect(asked[0].body).not.toContain("Ship it");
    expect(seen.map(s => s.url)).not.toContain(req.challenge);
    expect(get).not.toHaveBeenCalled();

    asked.length = 0;
    answer = "allow";
    h.reset!(); // the page loaded again
    await expect(h.call("approve", [req], { composer: false })).resolves.toEqual({ ok: true, message: "sent" });
    expect(asked.map(p => p.title)).toEqual(["See a request to approve or decline?", "Approve with your passkey?"]);
    expect(get).toHaveBeenCalledTimes(1);
  });

  it("says decline in the dialog when the service's challenge is to decline, and posts to the path asked for", async () => {
    const seen = routes({ challenge: { ...challenge, verdict: "decline" } });
    const get = credentials(assertionCred);
    const decline = { challenge: "/approve/v1/challenge/i1", assertion: "/approve/v1/assertion/i1?decline" };
    const prompt = vi.fn(async (_p: unknown) => "allow" as "allow" | "deny");
    const h = webauthnHandler(env(prompt), null as never);
    await expect(h.call("approve", [decline], pressed)).resolves.toEqual({ ok: true, message: "sent" });
    expect(prompt.mock.calls[0][0]).toMatchObject({ title: "Decline with your passkey?", allow: "Decline", deny: "Cancel", body: `${named} asks you to decline this message to reviewer:\n\nShip it` });
    expect(seen.map(s => s.url)).toContain(decline.assertion);
    expect(get).toHaveBeenCalledTimes(1);
    prompt.mockResolvedValue("deny");
    await expect(h.call("approve", [decline], pressed)).rejects.toMatchObject({ code: "cancelled", message: "the owner did not decline" });
    expect(get).toHaveBeenCalledTimes(1);
  });

  it("refuses a challenge with a verdict it does not know, with no dialog and no passkey", async () => {
    const get = credentials(assertionCred);
    const prompt = vi.fn(async () => "allow" as const);
    const h = webauthnHandler(env(prompt), null as never);
    for (const verdict of ["", "Decline", "forward", null, true]) {
      routes({ challenge: { ...challenge, verdict } });
      await expect(h.call("approve", [req], pressed)).rejects.toMatchObject({ code: "refused" });
    }
    expect(prompt).not.toHaveBeenCalled();
    expect(get).not.toHaveBeenCalled();
    expect(verdictOf({})).toBe("approve");
    expect(verdictOf({ verdict: "approve" })).toBe("approve");
  });

  it("reads no challenge once the view has closed, whatever the first dialog answered", async () => {
    const seen = routes();
    credentials(assertionCred);
    const h: Handler = webauthnHandler(env(async () => { h.dispose?.(); return "allow"; }), null as never);
    await expect(h.call("approve", [req], { composer: false })).rejects.toMatchObject({ code: "unavailable" });
    expect(seen.map(s => s.url)).not.toContain(req.challenge);
  });

  it("judges the gesture itself when the call brings no verdict: none counts here, so it asks first", async () => {
    routes();
    credentials(assertionCred);
    const prompt = vi.fn(async (_p: unknown) => "deny" as const);
    await expect(webauthnHandler(env(prompt), null as never).call("approve", [req])).rejects.toMatchObject({ code: "cancelled" });
    expect(prompt.mock.calls[0][0]).toMatchObject({ title: "See a request to approve or decline?" });
  });

  it("asks, then runs the passkey at top level and posts the assertion", async () => {
    const seen = routes();
    const get = credentials(assertionCred);
    const prompt = vi.fn(async (_p: unknown) => "allow" as const);
    const h = webauthnHandler(env(prompt), null as never);
    await expect(h.call("approve", [req], pressed)).resolves.toEqual({ ok: true, message: "sent" });
    expect(prompt).toHaveBeenCalledTimes(1);
    expect(prompt.mock.calls[0]).toEqual([expect.objectContaining({ title: "Approve with your passkey?", allow: "Approve", body: expect.stringContaining("Ship it") })]);
    expect(prompt.mock.calls[0][0]).not.toHaveProperty("always");
    const pk = get.mock.calls[0][0].publicKey;
    expect(new TextDecoder().decode(pk.challenge)).toBe("chal");
    expect(pk.userVerification).toBe("required");
    expect(new TextDecoder().decode(pk.allowCredentials[0].id)).toBe("cred");
    const post = seen.find(s => s.url === req.assertion)!;
    expect(post.init?.method).toBe("POST");
    // The shell's path as the Referer, same origin only, so the service can log where the approval came from.
    expect(post.init?.referrer).toBe(location.origin + location.pathname);
    expect(post.init?.referrerPolicy).toBe("same-origin");
    expect(JSON.parse(post.init!.body as string)).toEqual({ id: "cred", rawId: b64u("cred"), type: "public-key", response: { clientDataJSON: b64u("cd"), authenticatorData: b64u("ad"), signature: b64u("sig"), userHandle: null } });
  });

  it("asks no passkey on Cancel, a refused challenge, an undeclared path, or for another viewer", async () => {
    routes();
    const get = credentials(assertionCred);
    const no = webauthnHandler(env(async () => "deny"), null as never);
    await expect(no.call("approve", [req], pressed)).rejects.toMatchObject({ code: "cancelled" });
    routes({ challenge: { ok: false, reason: "expired" } });
    const yes = webauthnHandler(env(async () => "allow"), null as never);
    await expect(yes.call("approve", [req], pressed)).rejects.toMatchObject({ code: "refused", message: "expired" });
    await expect(yes.call("approve", [{ ...req, assertion: "/api/token" }], pressed)).rejects.toMatchObject({ code: "not_declared" });
    const visitor = webauthnHandler(env(async () => "allow", null), null as never);
    await expect(visitor.call("approve", [req], pressed)).rejects.toMatchObject({ code: "not_declared" });
    expect(get).not.toHaveBeenCalled();
  });

  it("says a cancelled passkey prompt is cancelled", async () => {
    routes();
    credentials(() => Promise.reject(new DOMException("no", "NotAllowedError")));
    const h = webauthnHandler(env(async () => "allow"), null as never);
    await expect(h.call("approve", [req], pressed)).rejects.toMatchObject({ code: "cancelled" });
  });
});
