// Pulling a hosted page (crates/clax-server/src/pull.rs), end to end: an
// agent of a local Clax not connected to a hosted one asks to connect so it
// can watch the owner's page there (as `connect_instance` asks). The tab
// `connect_instance` opens lands on the request's own page here
// (`/inbox?connect=<id>`); its button goes to the hosted approval page, and
// Approve there opens the page itself, never coming back through this Clax.
// The agent's watch (as `watch` makes it) pulls the page as a local
// artifact linked to it, and a version the agent publishes here goes up
// there.
import type { Page } from "@playwright/test";
import { api, expect, publish, publishNext, registerSession, startDaemon, test, until } from "./fixtures";
import { hostedDaemon, openAt, ownerOf } from "./hosted-helpers";

/** Every address `page`'s main frame is navigated to, in order. */
function navigations(page: Page): string[] {
  const seen: string[] = [];
  page.on("framenavigated", f => { if (f === page.mainFrame()) seen.push(f.url()); });
  return seen;
}

/** `urls` as the pages they are, a page reloaded or re-addressed in place counted once. */
function pagesOf(urls: string[], local: string, hosted: string, raid: string): string[] {
  const named = urls.map(u => {
    const x = new URL(u);
    if (x.origin === new URL(local).origin) return `local ${x.pathname}${x.pathname === "/inbox" && x.searchParams.has("connect") ? "?connect" : ""}`;
    if (x.origin === hosted && x.pathname === "/device") return "approval";
    if (x.origin === hosted && x.pathname === `/a/${raid}`) return "page";
    return u;
  });
  return named.filter((p, n) => p !== named[n - 1]);
}

test("an agent asks to watch a hosted page: its Connect page, Approve there, the page; pulled, and its new version goes up", async ({ browser }) => {
  const { d: hosted, origin } = await hostedDaemon();
  const local = await startDaemon();
  try {
    const owner = await ownerOf(browser, origin);
    const raid = (await publish(hosted.base, hosted.token, "Launch plan", { "index.html": "<title>Launch plan</title><h1>Launch plan</h1><p>Draft</p>" })).artifact.id;
    const url = `${origin}/a/${raid}`;

    // The agent asks to connect, to work on the page.
    const s = await registerSession(local.base, local.token);
    const asked = await api(local.base, local.token, "/api/remotes/requests", { method: "POST", body: JSON.stringify({ url, reason: "to work on the launch plan" }), session: s.id }) as { status: string; request: { id: string } };
    expect(asked.status).toBe("open");
    const id = asked.request.id;

    // The tab connect_instance opens: the request's own page, then its button, then Approve.
    const seen = navigations(owner);
    await owner.goto(`${local.base}/inbox?connect=${id}`);
    const card = owner.locator(`.cncard[data-request="${id}"]`);
    await expect(card.locator("h2")).toContainText("work on");
    await expect(card.locator(".for")).toContainText(url);
    await card.getByRole("button", { name: /^Continue to / }).click();
    await owner.waitForURL(u => u.origin === origin && u.pathname === "/device");
    await owner.getByRole("button", { name: "Approve" }).click();
    await owner.waitForURL(url);
    expect(pagesOf(seen, local.base, origin, raid)).toEqual([`local /inbox?connect`, "approval", "page"]);
    const approval = seen.findIndex(u => new URL(u).origin === origin);
    expect(seen.slice(approval).filter(u => new URL(u).origin === new URL(local.base).origin)).toEqual([]);

    // The daemon's own poll of the sign-in connects it.
    const waited = await api(local.base, local.token, `/api/remotes/requests/${id}?wait=50`, { session: s.id }) as { status: string };
    expect(waited.status).toBe("connected");

    // The agent's watch pulls it: a local artifact the page's URL now names.
    const there = await api(local.base, local.token, `/api/resolve?url=${encodeURIComponent(url)}`, { session: s.id }) as { kind: string; remote: string; artifact_id: string; url: string };
    expect(there).toMatchObject({ kind: "remote", artifact_id: raid });
    const w = await api(local.base, local.token, `/api/sessions/${s.id}/remote-watches`, { method: "PUT", session: s.id,
      body: JSON.stringify({ remote: there.remote, artifact_id: raid, url: there.url, replies_armed: true }) }) as { pulled: { artifact_id: string; version: number } };
    expect(w.pulled.version).toBe(1);
    const aid = w.pulled.artifact_id;
    expect(await api(local.base, local.token, `/api/resolve?url=${encodeURIComponent(url)}`, { session: s.id })).toMatchObject({ kind: "local", artifact_id: aid });

    // The agent's next version goes up there.
    await publishNext(local.base, local.token, s.id, aid, 1, { files: { "index.html": "<title>Launch plan</title><h1>Launch plan</h1><p>We ship on Friday.</p>" } });
    await until("the new version goes up", async () => {
      const v = await api(hosted.base, hosted.token, `/api/artifacts/${raid}`) as { artifact: { current_version: number } };
      return v.artifact.current_version === 2;
    });
    const frame = await openAt(owner, origin, raid, 2);
    await expect(frame.locator("p")).toHaveText("We ship on Friday.");
  } finally {
    await hosted.stop();
    await local.stop();
  }
});

test("the request's card in the inbox goes the same way: Approve on the hosted Clax opens the page", async ({ browser }) => {
  const { d: hosted, origin } = await hostedDaemon();
  const local = await startDaemon();
  try {
    const owner = await ownerOf(browser, origin);
    const raid = (await publish(hosted.base, hosted.token, "Launch plan", { "index.html": "<title>Launch plan</title><p>Draft</p>" })).artifact.id;
    const url = `${origin}/a/${raid}`;
    const s = await registerSession(local.base, local.token);
    const asked = await api(local.base, local.token, "/api/remotes/requests", { method: "POST", body: JSON.stringify({ url }), session: s.id }) as { request: { id: string } };

    const seen = navigations(owner);
    await owner.goto(`${local.base}/inbox?remote_request=${asked.request.id}`);
    const card = owner.locator(`.rcard[data-request="${asked.request.id}"]`);
    await card.getByRole("button", { name: /^Continue to / }).click();
    await owner.waitForURL(u => u.origin === origin && u.pathname === "/device");
    await owner.getByRole("button", { name: "Approve" }).click();
    await owner.waitForURL(url);
    expect(pagesOf(seen, local.base, origin, raid)).toEqual(["local /inbox", "approval", "page"]);
    const waited = await api(local.base, local.token, `/api/remotes/requests/${asked.request.id}?wait=50`, { session: s.id }) as { status: string };
    expect(waited.status).toBe("connected");
  } finally {
    await hosted.stop();
    await local.stop();
  }
});
