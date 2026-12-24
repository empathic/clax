// How many requests one load of an artifact page makes of the app host, by
// route: on a hosted Worker one object answers them all, one after another,
// so each request the page adds is time added to every one behind it. The
// page is a hosted Clax's person's (its owner, signed in), whose document
// carries the bootstrap block with everything the view first shows; the
// artifact has a thread sent to its agent and the agent's open question, so
// each of the thread list's parts asks for what it needs.
//
// What the block answers is not asked again as the page starts. The
// stream's first `ready` reads each list once, which covers whatever
// changed between the document and the subscription. Every request counts wherever it is made: with no shared
// worker the stream's hub runs in the page, where the test hears it.
import type { Browser, Page, Request } from "@playwright/test";
import { type Daemon, api, contentFrame, expect, publishAs, registerSession, requestFence, streamLive, test } from "./fixtures";
import { hostedDaemon, ownerOf, threadIn } from "./hosted-helpers";
import { ask } from "./questions-helpers";
import { holdShellTimers, settle } from "./time";

const PAGE = "<!doctype html><title>Roadmap</title><main><h2>Quarterly goals</h2><p>Ship the roadmap.</p></main>";

/** This viewer's approval requests on the artifact's threads. */
const APPROVALS = "GET /api/inbox?kind=approval&artifact=<artifact>&limit=200";

let d: Daemon | undefined;
test.afterEach(async () => { await d?.stop(); d = undefined; });

/** The app host's requests `page` makes from now on. `heard` has each as
 * its path and query; `count` counts the API's by method and route, the IDs in it
 * named by `ids`; `quiet` waits until each has been answered and the page,
 * painted twice, asks for nothing more. */
function appRequests(page: Page, origin: string, ids: Record<string, string>) {
  const heard: string[] = [];
  const seen: string[] = [];
  const open = new Set<Request>();
  const here = (url: string) => new URL(url).host === new URL(origin).host;
  const route = (method: string, url: string) => {
    const u = new URL(url);
    const path = Object.entries(ids).reduce((p, [name, id]) => p.replaceAll(id, `<${name}>`), u.pathname + u.search);
    return `${method} ${path.replace(/^\/api\/stream\/[^/?]+$/, "/api/stream/<stream>").replace(/^\/api\/queues\/[^/]+/, "/api/queues/<queue>")}`;
  };
  page.on("request", r => {
    if (!here(r.url())) return;
    const u = new URL(r.url());
    heard.push(u.pathname + u.search);
    if (!u.pathname.startsWith("/api/")) return;
    seen.push(route(r.method(), r.url()));
    open.add(r);
  });
  page.on("websocket", ws => { if (here(ws.url())) seen.push(route("WS", ws.url())); });
  const done = (r: Request) => { open.delete(r); };
  page.on("requestfinished", done);
  page.on("requestfailed", done);
  // The event stream's answer never ends: its headers are its answer.
  page.on("response", r => { if ((r.headers()["content-type"] ?? "").startsWith("text/event-stream")) open.delete(r.request()); });
  return {
    seen,
    count: () => Object.fromEntries([...new Set(seen)].sort().map(k => [k, seen.filter(s => s === k).length])),
    async quiet() {
      for (let before = -1; before !== seen.length;) {
        before = seen.length;
        await expect.poll(() => open.size, { message: "the page's requests to be answered" }).toBe(0);
        await settle(page);
        await settle(page);
        await requestFence(page, () => heard);
      }
    },
  };
}

/** The owner's page on a hosted daemon, about to load the artifact `aid`. */
async function seeded(browser: Browser) {
  const h = await hostedDaemon();
  d = h.d;
  const page = await ownerOf(browser, h.origin);
  const s = await registerSession(d.base, d.token, "claude", "load-requests");
  const aid = (await publishAs(d.base, d.token, s.id, "Roadmap", { "index.html": PAGE })).artifact.id;
  const tid = await threadIn(page, aid, "Two columns, please");
  expect(await page.evaluate(([a, t]) => fetch(`/api/artifacts/${a}/threads/${t}/send`, { method: "POST", headers: { "content-type": "application/json" }, body: "{}" }).then(r => r.status), [aid, tid] as const)).toBe(200);
  await api(d.base, d.token, `/api/artifacts/${aid}/threads/${tid}/comments`, { method: "POST", session: s.id, body: JSON.stringify({ body: "On it", author_kind: "agent" }) });
  await ask(d.base, d.token, s.id, { source: "ask", artifact_id: aid, questions: [{ question: "Should the goals lead?", header: "Goals", options: [{ label: "Yes" }, { label: "No" }] }] });
  await page.goto("about:blank");
  await page.addInitScript(() => { Reflect.deleteProperty(window, "SharedWorker"); });

  return { page, aid, url: `${h.origin}/a/${aid}`, asked: appRequests(page, h.origin, { artifact: aid, thread: tid }) };
}

test("a load of an artifact page asks each route no more often than it needs", async ({ browser }) => {
  const { page, aid, url, asked } = await seeded(browser);
  await page.goto(url);
  const frame = await contentFrame(page, aid, 1);
  await expect(frame.locator("h2")).toHaveText("Quarterly goals");
  await streamLive(page);
  await expect(page.locator(".thread-card")).toHaveCount(1);
  await expect(page.locator(".questions-slot .qcard")).toHaveCount(1);
  // The first `ready` of each topic has been acted on.
  for (const r of ["GET /api/artifacts/<artifact>", "GET /api/inbox/summary"]) await expect.poll(() => asked.seen, { message: "the stream's first refetch" }).toContain(r);
  await asked.quiet();
  const { [APPROVALS]: approvals, ...rest } = asked.count();
  expect(rest).toEqual({
    // The page: its site's code, this viewer's marks and presence, the live
    // socket, the feedback menu's badge and previews.
    "GET /api/token": 1,
    "POST /api/artifacts/<artifact>/site-code": 1,
    "PUT /api/viewers/me/seen": 1,
    "PUT /api/viewers/me/presence": 1,
    "WS /api/artifacts/<artifact>/live": 1,
    "GET /api/queues/<queue>/reporter/badge": 1,
    "GET /api/queues/<queue>/reporter/previews": 1,
    // The stream: its request, its topics, and the hub's notification baseline.
    "GET /api/stream": 1,
    "POST /api/stream/<stream>": 1,
    "GET /api/inbox?limit=1": 1,
    "GET /api/inbox?read=unread&limit=20": 1,
    // Its first `ready`, each list once.
    "GET /api/artifacts/<artifact>": 1,
    "GET /api/artifacts/<artifact>/threads?include_resolved=true&limit=200": 1,
    "GET /api/artifacts/<artifact>/drafts": 1,
    "GET /api/artifacts/<artifact>/presence": 1,
    "GET /api/inbox/summary": 1,
    "GET /api/questions?status=open&limit=200": 1,
  });
  // Not in the block: as the thread list opens, and as the threads are read
  // again, which share one where they fall together.
  expect(approvals).toBeGreaterThanOrEqual(1);
  expect(approvals).toBeLessThanOrEqual(2);
});

test("while the page's site is slow to start its session, only what the view shows beside it is asked: the stream and its refetches wait for the page", async ({ browser }) => {
  const { page, aid, url, asked } = await seeded(browser);
  // The shell's caps run only as the test moves its clock.
  await holdShellTimers(page);
  let start: () => void = () => {};
  const started = new Promise<void>(r => { start = r; });
  await page.route("**/_clax/session/start?*", async r => { await started; await r.continue(); });
  await page.goto(url, { waitUntil: "commit" });
  await expect(page.locator(".thread-card")).toHaveCount(1);
  await expect(page.locator(".questions-slot .qcard")).toHaveCount(1);
  // The last of what the view asks for after its first paint.
  await expect.poll(() => asked.seen).toContain("WS /api/artifacts/<artifact>/live");
  await expect.poll(() => asked.seen).toContain("GET /api/queues/<queue>/reporter/previews");
  await asked.quiet();
  expect(asked.count()).toEqual({
    "GET /api/token": 1,
    "PUT /api/viewers/me/seen": 1,
    "PUT /api/viewers/me/presence": 1,
    "WS /api/artifacts/<artifact>/live": 1,
    "GET /api/queues/<queue>/reporter/badge": 1,
    "GET /api/queues/<queue>/reporter/previews": 1,
    [APPROVALS]: 1,
  });
  const before = asked.seen.length;
  start();
  await expect((await contentFrame(page, aid, 1)).locator("h2")).toHaveText("Quarterly goals");
  await streamLive(page);
  // The site's code is the next thing asked, then the page's stream.
  expect(asked.seen[before]).toBe("POST /api/artifacts/<artifact>/site-code");
  expect(asked.seen.indexOf("GET /api/stream")).toBeGreaterThan(before);
});
