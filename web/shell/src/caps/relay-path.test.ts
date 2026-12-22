import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CapEnv } from "./host";
import { relayUrl } from "./relay-path";
import { reporterHandler } from "./reporter";
import { siteHandler } from "./site";
import { artifactOrigin } from "../origin";

const AID = "7q3k9mzx2b4t";
const QID = "01MAD02N2G05WXPMPKSY280S36";
const TID = "01MAD02N2G05WXPMPKSY280S37";
const env = { aid: AID } as unknown as CapEnv;

/** The spellings of `..` a browser resolves, and some it leaves to a server. */
const UPS = ["..", "%2e%2e", "%2E%2E", "%2e%2E", ".%2e", "%2E.", ".\t.", "%2e\n%2e", "%252e%252e", "%252E.", "%25252e%25252e"];

/** Relative and absolute paths from `under` (a path the relay serves) to `target`. */
function escapes(under: string, depth: number, target: string): string[] {
  const climb = (up: string, sep: string) => `${under}/${Array(depth).fill(up).join(sep)}${sep}${target}`;
  return [
    ...UPS.map(up => climb(up, "/")),
    climb("..", "\\"), climb("%2e%2e", "\\"), climb("..", "%2f"), climb("..", "%2F"), climb("%2e%2e", "%5c"), climb("..", "%252f"),
    `\\${under.slice(1)}/../${target}`,
    `/${target}`, `//${target}`, `/\\evil.example/${target}`, `//evil.example${under}`, `\\\\evil.example${under}`,
    `https://evil.example${under}`, `HTTPS:\\\\evil.example${under}`, `${location.origin}/${target}`, `${location.origin}${under}`,
    `@evil.example${under}`, `:80@evil.example${under}`, `.evil.example${under}`, ` ${under}`, `\t${under}`, `${under}#/../${target}`, "",
  ];
}

describe("a relay's path", () => {
  beforeEach(() => { artifactOrigin(AID, { domain: "localhost", scheme: "http", port: null, path: "/_clax/frame/" }); });
  afterEach(() => vi.unstubAllGlobals());

  const cases = [
    { name: "reporter", handler: () => reporterHandler(env, undefined as never), under: `/api/queues/${QID}/reporter/reports`, depth: 5, root: "" },
    { name: "reporter, below a report", handler: () => reporterHandler(env, undefined as never), under: `/api/queues/${QID}/reporter/reports/${TID}`, depth: 6, root: "" },
    { name: "site", handler: () => siteHandler(env, undefined as never), under: "/_clax/api/docs", depth: 6, root: `/_clax/frame/${AID}` },
    { name: "site, below a document", handler: () => siteHandler(env, undefined as never), under: "/_clax/api/docs/notes/n1", depth: 8, root: `/_clax/frame/${AID}` },
  ];
  for (const c of cases) {
    for (const [method, target] of [["GET", "api/token"], ["DELETE", "api/tags/T1"], ["POST", "api/browser-login"]]) {
      it(`${c.name}: no spelling of ${method} /${target} makes a request`, async () => {
        const f = vi.fn(async () => new Response("{}"));
        vi.stubGlobal("fetch", f);
        // The climb is long enough: a browser would ask for the target itself.
        expect(new URL(`${location.origin}${c.root}${escapes(c.under, c.depth, target)[1]}`).pathname).toBe(`/${target}`);
        for (const path of escapes(c.under, c.depth, target)) {
          const sent = c.handler().call("fetch", [{ method, path, headers: [], body: null }]);
          await expect(sent, JSON.stringify(path)).rejects.toMatchObject({ code: "invalid_argument" });
        }
        expect(f).not.toHaveBeenCalled();
      });
    }
  }

  it("relays every route of a queue's reporter, and no other of the queue's", async () => {
    const f = vi.fn(async (_u: string, _i: RequestInit) => new Response("{}"));
    vi.stubGlobal("fetch", f);
    const at = `/api/queues/${QID}`;
    const call = (path: string) => reporterHandler(env, undefined as never).call("fetch", [{ method: "GET", path, headers: [], body: null }]);
    const r = `${at}/reporter/reports`;
    const good = [r, `${r}?cursor=a%3Ab%2F..`, `${r}/${TID}`, `${r}/${TID}/comments`, `${r}/${TID}/clip`, `${r}/${TID}/comments/${TID}/clip`,
      `${r}/${TID}/verify`, `${r}/${TID}/reopen`, `${r}/${TID}/diagnostics?capture=1`, `${r}/${TID}/seen`,
      `${at}/reporter/badge`, `${at}/reporter/view-link`, `${at}/reporter/previews`];
    for (const path of good) await call(path);
    expect(f.mock.calls.map(([u]) => u)).toEqual(good.map(p => location.origin + p));
    expect(f.mock.calls.every(([, i]) => i.redirect === "error" && i.credentials === "omit")).toBe(true);
    for (const path of [at, `${at}/reporter`, `${at}/reporter/`, `${r}/`, `${r}/${TID}/other`, `${at}/reporter-tokens`, `${at}/reports/${TID}`, `${at}/page-reporter-token/x`]) {
      await expect(call(path), path).rejects.toMatchObject({ code: "invalid_argument" });
    }
  });

  it("relays every route of the site's API but the room, for this artifact alone", async () => {
    const f = vi.fn(async (_u: string, _i: RequestInit) => new Response("{}"));
    vi.stubGlobal("fetch", f);
    const call = (path: string) => siteHandler(env, undefined as never).call("fetch", [{ method: "GET", path, headers: [], body: null }]);
    const name = encodeURIComponent("a:b@c+d~e_f-g.h..i");
    const good = ["whoami", "artifact", "docs", "docs?collection=a%2Fb&where=%5B%5D", `docs/notes/${name}?lww=true`, "docs/a/b/c/d", "docs:batch", "docs:acquire", "docs:str_replace",
      "assets", `assets/${TID}`, `read/${AID}/docs?limit=2`, `read/${AID}/docs/notes/${name}`].map(p => `/_clax/api/${p}`);
    for (const path of good) await call(path);
    expect(f.mock.calls.map(([u]) => u)).toEqual(good.map(p => `${location.origin}/_clax/frame/${AID}${p}`));
    expect(f.mock.calls.every(([, i]) => i.redirect === "error")).toBe(true);
    for (const path of ["", "room", "room?peer=x", "docs/", "docs//a", "docs/a%2Fb", "docs/a%25b", "docsx", "assets/a/b", `read/${AID}`, `read/${AID}/assets`, "read/docs", "analytics"].map(p => `/_clax/api/${p}`)) {
      await expect(call(path), path).rejects.toMatchObject({ code: "invalid_argument" });
    }
  });

  it("keeps to the root it is given, a custom scheme's too", () => {
    const any = /./;
    expect(relayUrl("clax://x.c.clax.invalid", "/a/b?c=1", any)).toBe("clax://x.c.clax.invalid/a/b?c=1");
    expect(relayUrl("clax://x.c.clax.invalid", "/a/%2e%2e/b", any)).toBeNull();
    expect(relayUrl("https://h.example/root/", "/a", any)).toBe("https://h.example/root/a");
    expect(relayUrl("https://h.example/root", "/../a", any)).toBeNull();
    expect(relayUrl("not a URL", "/a", any)).toBeNull();
    expect(relayUrl("https://h.example", "/a", /^\/b$/)).toBeNull();
  });
});
