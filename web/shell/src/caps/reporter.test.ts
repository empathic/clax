import { afterEach, describe, expect, it, vi } from "vitest";
import type { CapEnv } from "./host";
import { reporterHandler } from "./reporter";
import { isAvailable } from "./availability";
import { artifactOrigin } from "../origin";

const AID = "7q3k9mzx2b4t";
const QID = "01MAD02N2G05WXPMPKSY280S36";
const env = { aid: AID } as unknown as CapEnv;
const handler = () => reporterHandler(env, undefined as never);
const body = (s: string) => new TextEncoder().encode(s).buffer;
const req = (o: Record<string, unknown>) => ({ method: "POST", path: `/api/queues/${QID}/reporter/reports`, headers: [["content-type", "application/json"]], body: body("{}"), ...o });

describe("reporter", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("relays nothing where the shell does not frame on a path", async () => {
    const f = vi.fn();
    vi.stubGlobal("fetch", f);
    await expect(handler().call("fetch", [req({})])).rejects.toMatchObject({ code: "capability_removed" });
    expect(f).not.toHaveBeenCalled();
  });

  it("is served only where the shell frames on a path, and no declaration grants it", () => {
    expect(isAvailable("reporter", { reporter: {} }, true, {})).toBe(false);
    expect(isAvailable("reporter", {}, false, { reporter: true })).toBe(true);
  });

  it("mints with the shell's session, sending only the JSON body and its type", async () => {
    artifactOrigin(AID, { domain: "localhost", scheme: "http", port: null, path: "/_clax/frame/" });
    const f = vi.fn(async (_u: string, _i: RequestInit) => new Response('{"token":"t","expires_at":1}', { status: 200, headers: { "content-type": "application/json" } }));
    vi.stubGlobal("fetch", f);
    const r = (await handler().call("fetch", [req({
      path: `/api/queues/${QID}/page-reporter-token`,
      headers: [["content-type", "application/json"], ["cookie", "x=y"], ["origin", "https://evil.example"], ["authorization", "Bearer x"]],
      body: body('{"public_key":"k"}'),
    })])) as { status: number; body: ArrayBuffer };
    const [url, init] = f.mock.calls[0];
    expect(url).toBe(`${location.origin}/api/queues/${QID}/page-reporter-token`);
    expect(init.method).toBe("POST");
    expect(init.credentials).toBe("same-origin");
    expect(init.headers).toEqual([["content-type", "application/json"]]);
    expect(new TextDecoder().decode(init.body as ArrayBuffer)).toBe('{"public_key":"k"}');
    expect(r.status).toBe(200);
    expect(new TextDecoder().decode(r.body)).toBe('{"token":"t","expires_at":1}');
  });

  it("relays a reporter call with no credentials, its token and signature byte-exact", async () => {
    artifactOrigin(AID, { domain: "localhost", scheme: "http", port: null, path: "/_clax/frame/" });
    const f = vi.fn(async (_u: string, _i: RequestInit) => new Response("{}", { status: 201 }));
    vi.stubGlobal("fetch", f);
    const headers = [["content-type", "application/json"], ["authorization", "Clax-Reporter abc"], ["clax-signature", "sig"], ["traceparent", "00-a-b-01"], ["x-other", "1"]];
    await handler().call("fetch", [req({ headers })]);
    const [url, init] = f.mock.calls[0];
    expect(url).toBe(`${location.origin}/api/queues/${QID}/reporter/reports`);
    expect(init.credentials).toBe("omit");
    expect(init.headers).toEqual(headers.slice(0, 4));
  });

  it("refuses any other path, a GET mint, a dot segment and an unknown method, before any request", async () => {
    artifactOrigin(AID, { domain: "localhost", scheme: "http", port: null, path: "/_clax/frame/" });
    const f = vi.fn();
    vi.stubGlobal("fetch", f);
    for (const o of [
      { path: "/api/artifacts" },
      { path: `/api/queues/${QID}/grants` },
      { path: `/api/queues/${QID}/reporter/../grants` },
      { path: `https://evil.example/api/queues/${QID}/reporter/reports` },
      { path: `//evil.example/api/queues/${QID}/reporter/reports` },
      { path: `/api/queues/${QID}/page-reporter-token`, method: "GET" },
      { method: "TRACE" },
    ]) {
      await expect(handler().call("fetch", [req(o)])).rejects.toMatchObject({ code: "invalid_argument" });
    }
    expect(f).not.toHaveBeenCalled();
  });
});
