import { test, expect, type Daemon, CONTRACT, openArtifact, publish, publishWith } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const partsLoaded = (frame: import("@playwright/test").Frame) =>
  frame.evaluate(() => performance.getEntriesByType("resource").map(e => e.name).filter(n => n.includes("/_clax/bridge/")));

{
  test(`loads comment mode lazily and says so when the page's CSP blocks it`, async ({ page }) => {
    const ok = await publish(d.base, d.token, "Parts", { "index.html": "<h1 id=h>Parts</h1>" });
    const frame = await openArtifact(page, d.base, ok.artifact.id, 1);
    // The comment part loads from the daemon's /_clax/bridge/, once the page has greeted.
    await expect.poll(async () => (await partsLoaded(frame)).some(n => /\/_clax\/bridge\/comment-[^/]+\.js$/.test(n))).toBe(true);
    const host = new URL(frame.url()).host;
    for (const n of await partsLoaded(frame)) expect(new URL(n).host).toBe(host);
    await page.getByRole("button", { name: "Comment", exact: true }).click();
    await expect.poll(() => frame.evaluate(() => document.documentElement.style.cursor)).toBe("crosshair");
    // Comment mode turned on starts the clip part.
    await expect.poll(async () => (await partsLoaded(frame)).some(n => /\/_clax\/bridge\/clip-[^/]+\.js$/.test(n))).toBe(true);

    // A full document, so its CSP is in its <head> (a fragment's is moved into
    // the skeleton's <body>, where a browser ignores it). The bridge comes
    // before it, so only the lazy parts are blocked.
    const blocked = await publish(d.base, d.token, "Strict", { "index.html": `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="script-src 'unsafe-inline'"></head><body><h1>Strict</h1></body></html>` });
    const strict = await openArtifact(page, d.base, blocked.artifact.id, 1);
    const alert = page.getByRole("alert");
    await expect(alert).toContainText("Comment mode could not load in this page");
    // Pressing Comment there tries again, and says why again when that fails
    // too, comment mode off, even once the notice was dismissed.
    await alert.getByRole("button", { name: "Dismiss" }).click();
    await expect(alert).toHaveCount(0);
    const comment = page.getByRole("button", { name: "Comment", exact: true });
    await comment.click();
    await expect(alert).toContainText("Comment mode could not load in this page");
    await expect(comment).toHaveAttribute("aria-pressed", "false");
    expect(await strict.evaluate(() => document.documentElement.style.cursor)).not.toBe("crosshair");
  });

  test(`a press of Comment loads a comment part that failed again, and the notice goes`, async ({ page }) => {
    const { artifact } = await publish(d.base, d.token, "Again", { "index.html": "<h1>Again</h1>" });
    // Every try of the first attempt fails; the press's loads.
    let tries = 0;
    await page.route(/\/_clax\/bridge\/comment[-.][^/]*\.js/, async route => {
      if (++tries <= 3) await route.fulfill({ status: 404, headers: { "access-control-allow-origin": "*" }, body: "gone" });
      else await route.continue();
    });
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    const alert = page.getByRole("alert");
    await expect(alert).toContainText("Comment mode could not load in this page");
    const comment = page.getByRole("button", { name: "Comment", exact: true });
    await comment.click();
    await expect.poll(() => frame.evaluate(() => document.documentElement.style.cursor)).toBe("crosshair");
    await expect(comment).toHaveAttribute("aria-pressed", "true");
    await expect(alert).toHaveCount(0);
    expect(tries).toBe(4);
  });

  test(`recovers from a comment part that failed: capabilities load, and a later need loads comment mode again`, async ({ page }) => {
    const html = `<!doctype html><html><head><title>Flaky</title></head><body><h1 id="t">Flaky</h1><button id="use">Use</button><p id="out">waiting</p>
<script>document.getElementById("use").onclick = async () => { const ok = await clax.comments.available; document.getElementById("out").textContent = ok ? "ready" : "unavailable"; };</script></body></html>`;
    const { artifact } = await publishWith(d.base, d.token, "Flaky", html, { comments: {} }, CONTRACT);
    // Every try of the comment part's first attempt fails (a daemon restarted
    // under the tab, say); a later one, and every other part, load.
    const seen: string[] = [];
    await page.route(/\/_clax\/bridge\/[^/]+\.js/, async route => {
      const u = new URL(route.request().url());
      seen.push(u.pathname.replace(/^.*\//, "").replace(/-[^.]+\.js$/, ".js") + u.search);
      if (/\/comment[-.]/.test(u.pathname) && seen.filter(s => s.startsWith("comment.js")).length <= 3) {
        await route.fulfill({ status: 404, headers: { "access-control-allow-origin": "*" }, body: "gone" });
      } else await route.continue();
    });
    const frame = await openArtifact(page, d.base, artifact.id, 1);
    await expect(page.getByRole("alert")).toContainText("Comment mode could not load in this page");
    // The capability members load on their own, with no request for the comment part's file.
    await frame.locator("#use").click();
    await expect(frame.locator("#out")).toHaveText("ready");
    expect(seen).toEqual(["comment.js", "comment.js?retry=1", "comment.js?retry=2", "caps.js"]);
    // After the backoff, a thread arriving makes the shell resolve anchors:
    // the comment part loads again under a retry query, and the pin shows.
    await frame.evaluate(ms => (globalThis as unknown as { claxTestClock: { advance(ms: number): void } }).claxTestClock.advance(ms), 2_200);
    const form = new FormData();
    form.set("anchor", JSON.stringify({ kind: "element", selector: "#t", quote: "Flaky", prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null }));
    form.set("body", "Retry me"); form.set("version", "1");
    expect((await fetch(`${d.base}/api/artifacts/${artifact.id}/threads`, { method: "POST", body: form })).status).toBe(201);
    await expect(page.locator(".thread-pin")).toHaveCount(1);
    expect(seen).toContain("comment.js?retry=3");
  });

  test(`a capability loads only its own part: db the origin part, room the origin part and its own, and never caps`, async ({ page }) => {
    const parts: string[] = [];
    page.on("request", r => { const m = new URL(r.url()).pathname.match(/^\/_clax\/bridge\/([a-z]+)[-.][^/]*$/); if (m) parts.push(m[1]); });
    const pageFor = (name: string) => `<!doctype html><html><head><title>${name}</title></head><body><button id="use">Use</button><p id="out">waiting</p>
<script>document.getElementById("use").onclick = async () => { const ok = await clax[${JSON.stringify(name)}].available; document.getElementById("out").textContent = ok ? "ready" : "unavailable"; };</script></body></html>`;

    const db = await publishWith(d.base, d.token, "Db part", pageFor("db"), { db: {} }, CONTRACT);
    let frame = await openArtifact(page, d.base, db.artifact.id, 1);
    await frame.locator("#use").click();
    await expect(frame.locator("#out")).toHaveText("ready");
    expect(parts).toContain("origin");
    expect(parts).not.toContain("caps");
    expect(parts).not.toContain("room");

    parts.length = 0;
    const room = await publishWith(d.base, d.token, "Room part", pageFor("room"), { room: {} }, CONTRACT);
    frame = await openArtifact(page, d.base, room.artifact.id, 1);
    await frame.locator("#use").click();
    // A granted room loads the room part, and never the caps part.
    await expect(frame.locator("#out")).toHaveText("ready");
    expect(parts).toContain("origin");
    expect(parts).toContain("room");
    expect(parts).not.toContain("caps");
  });

  // A smoke test only: Chromium honours an import map added after a module
  // load, so this passes with or without the bridge's wait for the parse.
  // bridge-parse-gate.test.ts guards that wait.
  test(`smoke: a page's own import map and comment mode work together`, async ({ page }) => {
    const html = `<!doctype html><script type="importmap">{"imports":{"greeting":"data:text/javascript,export default 'mapped'"}}</script>`
      + `<script type="module">import g from "greeting"; document.getElementById("out").textContent = g;</script><p id="out">waiting</p>`;
    const ok = await publish(d.base, d.token, "Import map", { "index.html": html });
    const frame = await openArtifact(page, d.base, ok.artifact.id, 1);
    await expect(frame.locator("#out")).toHaveText("mapped");
    await page.getByRole("button", { name: "Comment", exact: true }).click();
    await expect.poll(() => frame.evaluate(() => document.documentElement.style.cursor)).toBe("crosshair");
  });
}
