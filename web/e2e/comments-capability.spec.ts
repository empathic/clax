import { readFileSync } from "node:fs";
import { type Frame, type Page } from "@playwright/test";
import { test, expect, type Daemon, CONTRACT, reach, contentFrame, openArtifact, publishWith, nameField } from "./fixtures";
import { advance, pauseTime } from "./time";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const BOARD = readFileSync(new URL("./pages/board.html", import.meta.url), "utf8");

/** Runs the page's `window.viewerAct(comments)` (installed by `install`, with
 * `arg`) from the viewer's own click on a button put in the page for it, as
 * every write as the viewer needs (the strict gesture tier); resolves with
 * its result, or throws its error code. */
async function viewerDoes(page: Page, f: Frame, install: (arg: any) => void, arg?: unknown): Promise<unknown> {
  await f.evaluate(() => {
    const w = window as any;
    w.viewerOut = undefined;
    if (document.getElementById("act")) return;
    const b = document.createElement("button");
    b.id = "act";
    b.textContent = "act";
    b.style.cssText = "position:fixed;left:8px;top:8px;z-index:9";
    b.onclick = async () => {
      const c = w.clax.comments;
      w.viewerOut = await w.viewerAct(c).then((v: unknown) => ({ ok: v }), (e: { code: string }) => ({ err: e.code }));
    };
    document.body.append(b);
  });
  await f.evaluate(install, arg);
  await reach(page, f.locator("#act"));
  await page.mouse.down();
  await page.mouse.up();
  const out = await (await f.waitForFunction(() => (window as any).viewerOut)).jsonValue() as { ok?: unknown; err?: string };
  if (out.err) throw new Error(out.err);
  return out.ok;
}

test(`a page button opens the composer anchored on its element`, async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, `Board`, BOARD, { comments: { composer_only: true } }, CONTRACT);
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await expect(f.locator("#status")).not.toHaveText("waiting");
  await f.locator(".comment").click();
  await expect(f.locator("#status")).toHaveText(JSON.stringify({ opened: true }));
  const composer = page.locator(".composer");
  await expect(composer.locator(".composer-quote")).toContainText("Quarterly goals");
  await composer.locator("textarea").fill("Split this card in two.");
  await composer.getByRole("button", { name: "Post comment" }).click();
  const card = page.locator(".section-open .thread-card").first();
  await expect(card).toContainText("Split this card in two.");
  const threads = await (await fetch(`${d.base}/api/artifacts/${artifact.id}/threads`)).json();
  expect(threads.threads[0].anchor.selector).toBe("#goals");
  await reach(page, f.locator(".note"));
  await f.locator(".note").click();
  await expect(f.locator("#status")).toHaveText("not_granted");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test(`a page cannot open the composer without the viewer's gesture`, async ({ page }) => {
  const onLoad = `<!doctype html><html><head><title>On load</title></head><body><h2 id="t">Title</h2><p id="status">waiting</p>
<script>(async () => { const c = clax.comments; document.getElementById("status").textContent = JSON.stringify(await c.openComposer({ element: document.getElementById("t") })); })();</script></body></html>`;
  const { artifact } = await publishWith(d.base, d.token, `On load`, onLoad, { comments: { composer_only: true } }, CONTRACT);
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText(JSON.stringify({ opened: false }));
  await expect(page.locator(".composer")).toHaveCount(0);
});

test(`a page polling on a timer cannot ride the viewer's input to the shell`, async ({ page }) => {
  const poller = `<!doctype html><html><head><title>Poller</title></head><body><h2 id="t">Title</h2><p id="status">0</p>
<script>(async () => { const c = clax.comments; let n = 0; const s = document.getElementById("status");
setInterval(async () => { const r = await c.openComposer({ element: document.getElementById("t") }).catch(e => ({ code: e.code })); n++; s.textContent = n + " " + JSON.stringify(r); }, 150); })();</script></body></html>`;
  const { artifact } = await publishWith(d.base, d.token, `Poller`, poller, { comments: { composer_only: true } }, CONTRACT);
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toContainText("opened");
  // The viewer types in the shell while the page polls.
  const name = await nameField(page);
  await name.click();
  await name.pressSequentially("Sam", { delay: 120 });
  const seen = Number((await f.locator("#status").textContent())!.split(" ")[0]);
  await expect.poll(async () => Number((await f.locator("#status").textContent())!.split(" ")[0])).toBeGreaterThan(seen + 2);
  await expect(page.locator(".composer")).toHaveCount(0);
});

test(`create asks once, then posts as the viewer`, async ({ page, freshDaemon }) => {
  // A daemon of its own: the owner is one viewer per daemon, and this test
  // needs it unnamed.
  d = freshDaemon;
  const { artifact } = await publishWith(d.base, d.token, `Notes`, BOARD, { comments: {} }, CONTRACT);
  await page.clock.install();
  const f = await openArtifact(page, d.base, artifact.id, 1);
  // The page's script has set up its buttons.
  await expect(f.locator("#status")).not.toHaveText("waiting");
  await f.locator(".note").click();
  const allow = page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true });
  await expect(allow).toBeEnabled();
  // From the Allow click on, the page's time stands still but for the
  // shell's clock, which the test advances: the 5.5 s after it end only
  // when the test moves past them, however long a loaded machine takes.
  await pauseTime(page);
  await allow.click();
  await expect(f.locator("#status")).toHaveText("created string");
  // Every write as the viewer needs their click in the page 5.5 s clear of
  // their input to the shell (the Allow click): within it, click again.
  await reach(page, f.locator(".note"));
  await f.locator(".note").click();
  await expect(f.locator("#status")).toHaveText("shell_input_recent");
  await advance(page, 5_700);
  await page.clock.resume();
  await f.locator(".note").click();
  await expect(f.locator("#status")).toHaveText("created string");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator(".section-open .thread-card")).toHaveCount(2);

  await expect(page.locator(".section-open .thread-card .via-page")).toHaveCount(2);
  const storeIds = async () => ((await (await fetch(`${d.base}/api/artifacts/${artifact.id}/threads?include_resolved=true`)).json()).threads as { id: string }[]).map(t => t.id);

  // The page reads every message the shell posts to it: the thread anchors it
  // is sent carry opaque handles, and neither they nor store IDs let it act.
  await f.evaluate(() => {
    (window as any).seen = [];
    addEventListener("message", e => { if (e.data?.type === "clax:resolve-anchors") (window as any).seen.push(...e.data.anchors.map((a: { id: string }) => a.id)); });
  });
  const tid = await viewerDoes(page, f, () => {
    (window as any).viewerAct = async (c: any) => {
      const r = await c.create({ anchor: await c.anchorFor(document.querySelector("h2")), text: "Temporary note." });
      await c.resolve(r.threadId, true);
      return r.threadId as string;
    };
  }) as string;
  await expect(page.locator(".thread-card", { hasText: "Temporary note." })).toHaveCount(1);
  const ids = await storeIds();
  expect(ids).toHaveLength(3);
  expect(ids).not.toContain(tid);
  await expect.poll(() => f.evaluate(() => (window as any).seen.length as number)).toBeGreaterThan(0);
  const seen = await f.evaluate(() => (window as any).seen as string[]);
  for (const id of seen) expect(ids).not.toContain(id);
  const codes = await viewerDoes(page, f, cands => {
    (window as any).viewerAct = (c: any) => Promise.all((cands as string[]).map(id => c.delete(id).then(() => "deleted", (e: { code: string }) => e.code)));
  }, [...seen, ...ids]) as string[];
  expect(new Set(codes)).toEqual(new Set(["not_found"]));
  expect(await storeIds()).toHaveLength(3);

  // A second view of the same (unnamed) viewer, without the token: it
  // follows changes through the event stream and, unnamed, may not delete
  // even a thread its own page wrote.
  const other = await page.context().newPage();
  await other.route("**/api/token", r => r.fulfill({ status: 403, contentType: "application/json", body: JSON.stringify({ error: { code: "not_loopback", message: "no token here" } }) }));
  const g = await openArtifact(other, d.base, artifact.id, 1);
  await expect(other.locator(".section-open .thread-card")).toHaveCount(2);
  const refused = await viewerDoes(other, g, () => {
    (window as any).viewerAct = async (c: any) => {
      const r = await c.create({ anchor: await c.anchorFor(document.querySelector("h2")), text: "From the second view." });
      return c.delete(r.threadId).then(() => "deleted", (e: { code: string }) => e.code);
    };
  });
  expect(refused).toBe("forbidden");
  await expect(other.locator(".section-open .thread-card")).toHaveCount(3);
  await viewerDoes(page, f, id => { (window as any).viewerAct = (c: any) => c.resolve(id, false); }, tid);
  await expect(other.locator(".section-open .thread-card")).toHaveCount(4);
  const before = await storeIds();
  await viewerDoes(page, f, id => { (window as any).viewerAct = (c: any) => c.delete(id); }, tid);
  await expect(page.locator(".thread-card", { hasText: "Temporary note." })).toHaveCount(0);
  await expect(other.locator(".section-open .thread-card")).toHaveCount(3);
  const after = await storeIds();
  expect(after).toHaveLength(before.length - 1);
  const gone = before.find(id => !after.includes(id))!;
  expect((await fetch(`${d.base}/api/artifacts/${artifact.id}/threads/${gone}`)).status).toBe(404);
  await other.close();
});

test(`a custom anchor thread survives a republish`, async ({ page }) => {
  const caps = { comments: { customAnchors: true } };
  const { artifact } = await publishWith(d.base, d.token, `Canvas`, BOARD, caps, CONTRACT);
  let f = await openArtifact(page, d.base, artifact.id, 1);
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(f.locator("#status")).toHaveText("mode true");
  // The bridge's own hover outline stands down while the page anchors.
  await f.locator("#goals h2").hover();
  await f.locator("#goals p").hover();
  await expect(f.locator("clax-overlay .o")).toBeHidden();
  await f.locator("#canvas").click({ position: { x: 50, y: 50 } });
  const composer = page.locator(".composer");
  await expect(composer.locator(".composer-quote")).toContainText("Red square");
  await composer.locator("textarea").fill("Make it blue.");
  await composer.getByRole("button", { name: "Post comment" }).click();
  await expect(page.locator("button.thread-pin")).toHaveCount(1);
  // The pin follows the page's placement when the frame scrolls.
  const top = async () => (await page.locator("button.thread-pin").boundingBox())!.y;
  const before = await top();
  await f.evaluate(() => window.scrollBy(0, 40));
  await expect.poll(top).toBeLessThan(before - 30);
  await f.evaluate(() => window.scrollTo(0, 0));
  await expect.poll(top).toBeGreaterThan(before - 5);
  // Out of comment mode the pin stays and keeps following the page.
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(f.locator("#status")).toHaveText("mode false");
  await f.evaluate(() => window.scrollBy(0, 40));
  await expect.poll(top).toBeLessThan(before - 30);
  await f.evaluate(() => window.scrollTo(0, 0));
  await expect.poll(top).toBeGreaterThan(before - 5);
  const stored = await (await fetch(`${d.base}/api/artifacts/${artifact.id}/threads`)).json();
  expect(stored.threads[0].anchor).toMatchObject({ kind: "custom", custom_name: "shape-red", quote: null });
  expect(stored.threads[0].comments[0].via_page).toBe(false);
  const res = await fetch(`${d.base}/api/artifacts/${artifact.id}/versions`, {
    method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
    body: JSON.stringify({ if_version: 1, files: { "index.html": { content: BOARD, encoding: "utf8" } } }),
  });
  expect(res.status).toBe(201);
  await page.locator(".topbar").getByRole("button", { name: "Reload" }).click();
  f = await contentFrame(page, artifact.id, 2);
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await expect(f.locator("#status")).toHaveText("mode true");
  await expect(page.locator("button.thread-pin")).toHaveCount(1);
});

test(`comments.sendToClaude succeeds when an armed watching session replaces an ended owner`, async ({ page, freshDaemon }) => {
  d = freshDaemon;
  const auth = { "content-type": "application/json", authorization: `Bearer ${d.token}` };
  // Session 1 creates the artifact and then ends.
  const s1 = (await (await fetch(`${d.base}/api/sessions`, {
    method: "POST", headers: auth,
    body: JSON.stringify({ harness: "claude", harness_session_id: "e2e-owner-1", cwd: "/tmp" }),
  })).json()).session.id as string;
  const created = await (await fetch(`${d.base}/api/artifacts`, {
    method: "POST", headers: { ...auth, "x-clax-session": s1 },
    body: JSON.stringify({
      title: "Handoff Page",
      capabilities: { comments: {} },
      files: { "index.html": { content: BOARD, encoding: "utf8" } },
    }),
  })).json();
  const aid = created.artifact.id as string;
  await fetch(`${d.base}/api/sessions/${s1}`, {
    method: "PATCH", headers: auth, body: JSON.stringify({ ended: true }),
  });

  // Session 2 watches the artifact with replies armed.
  const s2 = (await (await fetch(`${d.base}/api/sessions`, {
    method: "POST", headers: auth,
    body: JSON.stringify({ harness: "claude", harness_session_id: "e2e-watcher-2", cwd: "/tmp" }),
  })).json()).session.id as string;
  const watchRes = await fetch(`${d.base}/api/sessions/${s2}/watches/${aid}`, {
    method: "PUT", headers: auth,
    body: JSON.stringify({ replies_armed: true }),
  });
  expect(watchRes.ok).toBe(true);

  const f = await openArtifact(page, d.base, aid, 1);
  await expect(f.locator("#status")).not.toHaveText("waiting");

  // canSendToClaude resolves "available" even though owner_live is false.
  const canSend = await f.evaluate(async () => (await (window as any).claude.use("comments")).canSendToClaude());
  expect(canSend).toBe("available");

  // Install a button that calls sendToClaude on viewer click, then approve the consent dialog.
  await f.evaluate(() => {
    const w = window as any;
    w.sendOut = undefined;
    const b = document.createElement("button");
    b.id = "send-btn";
    b.textContent = "Send";
    b.style.cssText = "position:fixed;left:8px;top:8px;z-index:9";
    b.onclick = async () => {
      const c = await w.claude.use("comments");
      const anchor = await c.anchorFor(document.querySelector("h2"));
      w.sendOut = await c.sendToClaude({ anchor, text: "From page to watcher" }).then(
        (v: unknown) => ({ ok: v }),
        (e: { code: string }) => ({ err: e.code }),
      );
    };
    document.body.append(b);
  });
  await reach(page, f.locator("#send-btn"));
  await f.locator("#send-btn").click();
  const allow = page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true });
  await expect(allow).toBeEnabled();
  await allow.click();
  const out = await (await f.waitForFunction(() => (window as any).sendOut)).jsonValue() as { ok?: { threadId: string }; err?: string };
  expect(out.err).toBeUndefined();
  expect(out.ok?.threadId).toMatch(/^t_/);

  // Session 2 receives the page-sent comment in its feedback poll.
  const fb = await (await fetch(`${d.base}/api/sessions/${s2}/feedback?tier=piggyback`, {
    headers: { authorization: `Bearer ${d.token}` },
  })).json();
  expect(fb.feedback).toHaveLength(1);
  expect(fb.feedback[0].body).toBe("From page to watcher");
  expect(fb.feedback[0].via_page).toBe(true);
});
