// Pulling a hosted page (crates/clax-server/src/pull.rs), end to end: an
// agent of a local Clax not connected to a hosted one asks to connect so it
// can watch the owner's page there (as `connect_instance` asks); the owner
// presses Connect on the request's card in the local inbox, approves on the
// hosted approval page, and the tab lands on that page. The agent's watch
// (as `watch` makes it) pulls the page as a local artifact linked to it, and
// a version the agent publishes here goes up there.
import { api, expect, publish, publishNext, registerSession, startDaemon, test, until } from "./fixtures";
import { hostedDaemon, openAt, ownerOf } from "./hosted-helpers";

test("an agent asks to watch a hosted page: Connect, Approve, back on the page, pulled, and its new version goes up", async ({ browser }) => {
  const { d: hosted, origin } = await hostedDaemon();
  const local = await startDaemon();
  try {
    const owner = await ownerOf(browser, origin);
    const raid = (await publish(hosted.base, hosted.token, "Launch plan", { "index.html": "<title>Launch plan</title><h1>Launch plan</h1><p>Draft</p>" })).artifact.id;
    const url = `${origin}/a/${raid}`;

    // The agent asks to connect, to read the page.
    const s = await registerSession(local.base, local.token);
    const asked = await api(local.base, local.token, "/api/remotes/requests", { method: "POST", body: JSON.stringify({ url, reason: "to work on the launch plan" }), session: s.id }) as { status: string; request: { id: string } };
    expect(asked.status).toBe("open");

    // Connect, then Approve there: the tab comes back, then lands on the page.
    await owner.goto(`${local.base}/inbox?remote_request=${asked.request.id}`);
    const card = owner.locator(`.rcard[data-request="${asked.request.id}"]`);
    await expect(card).toContainText(url);
    await card.getByRole("button", { name: "Connect" }).click();
    await owner.waitForURL(u => u.origin === origin && u.pathname === "/device");
    await owner.getByRole("button", { name: "Approve" }).click();
    await owner.waitForURL(url);
    expect(await api(local.base, local.token, `/api/remotes/requests/${asked.request.id}`, { session: s.id })).toMatchObject({ status: "connected" });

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
