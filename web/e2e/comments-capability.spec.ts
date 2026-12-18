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

test("openComposer anchors beside its target, flips on collision, respects placement hints, falls back on narrow viewports, and stays below notices", async ({ page }) => {
  const html = `<!doctype html><html><head><meta charset="utf-8"><title>Placement</title><style>
    body { margin: 0; font: 14px system-ui, sans-serif; }
    .box { position: fixed; width: 140px; height: 44px; padding: 6px; border: 1px solid #999; }
    #left-box { left: 24px; top: 140px; }
    #right-box { right: 24px; top: 140px; }
    #top-box { left: 24px; top: 12px; }
  </style></head><body>
    <div class="box" id="left-box"><button id="open-left">Left</button> <button id="open-side">Side</button> <button id="open-corner">Corner</button></div>
    <div class="box" id="right-box"><button id="open-right">Right</button></div>
    <div class="box" id="top-box"><button id="open-top">Top</button></div>
    <p id="ready">waiting</p>
    <script>(async () => {
      const c = await claude.use("comments");
      const left = document.getElementById("left-box");
      const right = document.getElementById("right-box");
      const top = document.getElementById("top-box");
      document.getElementById("open-left").onclick = () => c.openComposer({ element: left });
      document.getElementById("open-right").onclick = () => c.openComposer({ element: right });
      document.getElementById("open-side").onclick = () => c.openComposer({ element: left }, { placement: "side" });
      document.getElementById("open-corner").onclick = () => c.openComposer({ element: left }, { placement: "corner" });
      document.getElementById("open-top").onclick = () => c.openComposer({ element: top });
      document.getElementById("ready").textContent = "ready";
    })();</script>
  </body></html>`;
  const { artifact } = await publishWith(d.base, d.token, "Placement", html, { comments: { composer_only: true } });
  await page.setViewportSize({ width: 1280, height: 800 });
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await expect(f.locator("#ready")).toHaveText("ready");
  const stage = page.locator(".stage");
  const composer = page.locator(".composer");

  // 1. Default "near" on a left-side target anchors to its right inside the stage.
  await f.locator("#open-left").click();
  await expect(composer).toHaveClass(/\banchored\b/);
  const sb = (await stage.boundingBox())!;
  const lb = (await f.locator("#left-box").boundingBox())!;
  const cbLeft = (await composer.boundingBox())!;
  expect(cbLeft.x).toBeGreaterThanOrEqual(lb.x + lb.width);
  expect(cbLeft.x + cbLeft.width).toBeLessThanOrEqual(sb.x + sb.width);
  expect(cbLeft.y).toBeGreaterThanOrEqual(sb.y);
  await composer.getByRole("button", { name: "Cancel" }).click();
  await expect(composer).toHaveCount(0);

  // 2. Default "near" on a right-side target flips to its left inside the stage.
  await reach(page, f.locator("#open-right"));
  await f.locator("#open-right").click();
  await expect(composer).toHaveClass(/\banchored\b/);
  const rb = (await f.locator("#right-box").boundingBox())!;
  const cbRight = (await composer.boundingBox())!;
  expect(cbRight.x + cbRight.width).toBeLessThanOrEqual(rb.x);
  expect(cbRight.x).toBeGreaterThanOrEqual(sb.x);
  await composer.getByRole("button", { name: "Cancel" }).click();
  await expect(composer).toHaveCount(0);

  // 3. Explicit placement: "side" aligns horizontally to the stage's right edge.
  await reach(page, f.locator("#open-side"));
  await f.locator("#open-side").click();
  await expect(composer).toHaveClass(/\banchored\b/);
  const cbSide = (await composer.boundingBox())!;
  expect(sb.x + sb.width - (cbSide.x + cbSide.width)).toBeLessThanOrEqual(24);
  expect(Math.abs(cbSide.y - lb.y)).toBeLessThanOrEqual(24);
  await composer.getByRole("button", { name: "Cancel" }).click();
  await expect(composer).toHaveCount(0);

  // 4. Explicit placement: "corner" docks in the bottom-right corner without .anchored.
  await reach(page, f.locator("#open-corner"));
  await f.locator("#open-corner").click();
  await expect(composer).toBeVisible();
  await expect(composer).not.toHaveClass(/\banchored\b/);
  await composer.getByRole("button", { name: "Cancel" }).click();
  await expect(composer).toHaveCount(0);

  // 5. Notice banner stays layered above a top-anchored composer.
  await page.route(`**/api/artifacts/${artifact.id}/threads`, r =>
    r.request().method() === "POST"
      ? r.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: { code: "internal", message: "boom" } }) })
      : r.continue(),
  );
  await reach(page, f.locator("#open-top"));
  await f.locator("#open-top").click();
  await expect(composer).toHaveClass(/\banchored\b/);
  await composer.locator("textarea").fill("Check stacking");
  await composer.getByRole("button", { name: "Post comment" }).click();
  const notice = page.locator(".banner.notice");
  await expect(notice).toBeVisible();
  const [noticeZ, composerZ] = await page.evaluate(() => [
    Number(getComputedStyle(document.querySelector(".banner.notice")!).zIndex),
    Number(getComputedStyle(document.querySelector(".composer")!).zIndex),
  ]);
  expect(noticeZ).toBeGreaterThan(composerZ);
  await page.unroute(`**/api/artifacts/${artifact.id}/threads`);
  // 6. Resizing to a narrow viewport falls back from anchored to the bottom sheet.
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(composer).not.toHaveClass(/\banchored\b/);
  const pageTab = page.locator(".phone-tabs button", { hasText: "Page" });
  if (await pageTab.isVisible()) await pageTab.click();
  await composer.getByRole("button", { name: "Cancel" }).click();
  await expect(composer).toHaveCount(0);
});

test("openComposer on a narrow viewport opens directly as a bottom sheet", async ({ page }) => {
  const html = `<!doctype html><html><head><meta charset="utf-8"><title>Narrow</title></head><body>
    <div id="box" style="margin:24px"><button id="open">Comment</button></div>
    <p id="ready">waiting</p>
    <script>(async () => {
      const c = await claude.use("comments");
      document.getElementById("open").onclick = () => c.openComposer({ element: document.getElementById("box") });
      document.getElementById("ready").textContent = "ready";
    })();</script>
  </body></html>`;
  const { artifact } = await publishWith(d.base, d.token, "Narrow", html, { comments: { composer_only: true } });
  await page.setViewportSize({ width: 390, height: 844 });
  const f = await openArtifact(page, d.base, artifact.id, 1);
  await expect(f.locator("#ready")).toHaveText("ready");
  await f.locator("#open").click();
  const composer = page.locator(".composer");
  await expect(composer).toBeVisible();
  await expect(composer).not.toHaveClass(/\banchored\b/);
  await composer.getByRole("button", { name: "Cancel" }).click();
});
