import { afterEach, describe, expect, it, vi } from "vitest";
import { snippetFromTag } from "./loader";
import { PAGE_AUTH, pageRelay } from "./page-relay";

const INSTANCE = "https://clax.example";
const QID = "01MAD02N2G05WXPMPKSY280S36";

type Posted = { msg: { type: string; id: string; ns: string; method: string; args: [{ method: string; path: string; headers: [string, string][]; body: ArrayBuffer | null }] }; origin: string };

/** A frame's window: each `clax:call` posted to it (for its bridge) is answered with `answer`, from the parent or as `from` says. The parent itself takes no message. */
function framed(answer: (m: Posted["msg"]) => unknown, from = { origin: INSTANCE, sameParent: true }) {
  const listeners = new Set<(e: MessageEvent) => void>();
  const posted: Posted[] = [];
  // Resolves once the answer has been handed to every listener.
  let done = () => {};
  const answered = new Promise<void>(r => { done = r; });
  const parent = { postMessage: () => { throw new Error("the overlay posted to the shell itself"); } };
  const win = {
    parent,
    postMessage: (msg: Posted["msg"], origin: string) => {
      posted.push({ msg, origin });
      queueMicrotask(() => {
        const e = { source: from.sameParent ? parent : {}, origin: from.origin, data: answer(msg) } as unknown as MessageEvent;
        for (const l of [...listeners]) l(e);
        done();
      });
    },
    addEventListener: (_t: string, l: (e: MessageEvent) => void) => listeners.add(l),
    removeEventListener: (_t: string, l: (e: MessageEvent) => void) => listeners.delete(l),
  } as unknown as Window;
  return { win, posted, listeners, answered };
}

const ok = (status: number, body: string) => (m: Posted["msg"]) => ({ type: "clax:call-result", id: m.id, ok: true, value: { status, headers: [["content-type", "application/json"]], body: new TextEncoder().encode(body).buffer } });

describe("page relay (data-auth=\"clax:page\")", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("keeps clax:page from the tag as it is", () => {
    const tag = document.createElement("script");
    tag.src = `${INSTANCE}/_clax/overlay.js`;
    tag.dataset.container = QID;
    tag.dataset.auth = PAGE_AUTH;
    expect(snippetFromTag(tag, "https://clax.example/_clax/frame/abc/_clax/v/1/")?.auth).toBe("clax:page");
  });

  it("mints through the shell's reporter capability, by the page's own bridge, and answers the token", async () => {
    const f = framed(ok(200, '{"token":"tok","expires_at":"2026-12-21T00:00:00Z"}'));
    const { auth } = pageRelay(f.win, INSTANCE, QID);
    await expect(auth("pk", { traceparent: "00-a-b-01" })).resolves.toEqual({ token: "tok", expires_at: "2026-12-21T00:00:00Z" });
    const [{ msg, origin }] = f.posted;
    expect(origin).toBe("*");
    expect(msg).toMatchObject({ type: "clax:call", ns: "reporter", method: "fetch" });
    expect(msg.id).toMatch(/^overlay:/);
    const req = msg.args[0];
    expect(req.method).toBe("POST");
    expect(req.path).toBe(`/api/queues/${QID}/page-reporter-token`);
    expect(req.headers).toEqual([["content-type", "application/json"], ["traceparent", "00-a-b-01"]]);
    expect(JSON.parse(new TextDecoder().decode(req.body!))).toEqual({ public_key: "pk" });
    expect(f.listeners.size).toBe(0);
  });

  it("relays a signed call's method, path, headers and body, and answers the status and body", async () => {
    const f = framed(ok(201, '{"id":"r1"}'));
    const { fetch } = pageRelay(f.win, INSTANCE, QID);
    const res = await fetch(`${INSTANCE}/api/queues/${QID}/reporter/reports?x=1`, {
      method: "POST", credentials: "omit",
      headers: { authorization: "Clax-Reporter tok", "clax-signature": "sig", "content-type": "application/json" },
      body: new TextEncoder().encode("{}"),
    });
    expect(res.status).toBe(201);
    expect(await res.json()).toEqual({ id: "r1" });
    const req = f.posted[0].msg.args[0];
    expect(req.path).toBe(`/api/queues/${QID}/reporter/reports?x=1`);
    expect(req.headers).toEqual(expect.arrayContaining([["authorization", "Clax-Reporter tok"], ["clax-signature", "sig"]]));
    expect(new TextDecoder().decode(req.body!)).toBe("{}");
  });

  it("refuses a call to another origin without asking the shell", async () => {
    const f = framed(ok(200, "{}"));
    const { fetch } = pageRelay(f.win, INSTANCE, QID);
    await expect(fetch("https://evil.example/api/queues/q/reporter/reports", { method: "GET" })).rejects.toThrow(TypeError);
    expect(f.posted).toHaveLength(0);
  });

  it("takes no answer from another window or origin, and fails on the shell's refusal", async () => {
    const stray = framed(ok(200, '{"token":"forged","expires_at":""}'), { origin: "https://evil.example", sameParent: true });
    const { auth } = pageRelay(stray.win, INSTANCE, QID);
    void auth("pk").catch(() => {});
    await stray.answered;
    // An answer taken drops its listener at once, so one still there took none.
    expect(stray.listeners.size).toBe(1);

    const other = framed(ok(200, '{"token":"forged","expires_at":""}'), { origin: INSTANCE, sameParent: false });
    void pageRelay(other.win, INSTANCE, QID).auth("pk").catch(() => {});
    await other.answered;
    expect(other.listeners.size).toBe(1);

    const refused = framed(m => ({ type: "clax:call-result", id: m.id, ok: false, error: { code: "not_granted", message: "reporter is not available to this view" } }));
    await expect(pageRelay(refused.win, INSTANCE, QID).auth("pk")).rejects.toThrow(/not_granted/);
    const denied = framed(ok(403, '{"error":{"code":"wrong_origin"}}'));
    await expect(pageRelay(denied.win, INSTANCE, QID).auth("pk")).rejects.toMatchObject({ code: "wrong_origin", status: 403 });
  });

  it("is refused outside a frame", () => {
    const top = {} as { parent?: unknown };
    top.parent = top;
    expect(() => pageRelay(top as unknown as Window, INSTANCE, QID)).toThrow(/frames/);
  });
});
