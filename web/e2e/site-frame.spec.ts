// Each artifact framed on its own site origin (docs/superpowers/specs/
// 2026-10-21-clax-run-site-origins-design.md, "The shell and the bridge"):
// the frame opens through the site's handshake, unsandboxed, so each
// artifact's storage is its own; no other site may frame a site page; and
// when the frame cannot sign in, the stage offers the page in a tab (while
// hosted link-shared and world-open sites still render inline without
// cookies).
import { createServer, request as httpRequest } from "node:http";
import { type AddressInfo, createServer as createTcpServer } from "node:net";
import type { Page } from "@playwright/test";
import { NO_KEY_CONFIG, test, expect, type Daemon, contentFrame, openArtifact, publish, startDaemon } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

/** Strips all Cookie and Set-Cookie headers on `aid`'s site host to model a
 * browser (such as iOS WebKit) that blocks cross-site iframe cookies. */
async function stripSiteCookies(page: Page, aid: string, onSession?: () => void): Promise<void> {
  await page.route(`http://${aid}.localhost:*/**`, async r => {
    const u = new URL(r.request().url());
    if (u.pathname === "/_clax/session") onSession?.();
    // The browser adds its Sec-Fetch headers after interception: mirror the
    // iframe navigation and same-origin subresource/fetch headers Chromium sends.
    const nav: Record<string, string> = r.request().isNavigationRequest()
      ? { "sec-fetch-mode": "navigate", "sec-fetch-dest": "iframe" }
      : { "sec-fetch-mode": "cors", "sec-fetch-dest": "empty", "sec-fetch-site": "same-origin" };
    const headers: Record<string, string> = { ...(await r.request().allHeaders()), ...nav, host: u.host };
    delete headers.cookie;
    const res = await new Promise<{ status: number; headers: Record<string, string>; body: Buffer }>((resolve, reject) => {
      const req = httpRequest({ host: "127.0.0.1", port: u.port, path: u.pathname + u.search, method: r.request().method(), headers }, answer => {
        const chunks: Buffer[] = [];
        answer.on("data", (c: Buffer) => { chunks.push(c); });
        answer.on("end", () => {
          const h: Record<string, string> = {};
          for (const [k, v] of Object.entries(answer.headers)) if (k !== "set-cookie" && v !== undefined) h[k] = String(v);
          resolve({ status: answer.statusCode ?? 502, headers: h, body: Buffer.concat(chunks) });
        });
      });
      req.on("error", reject);
      req.end(r.request().postDataBuffer() ?? undefined);
    });
    await r.fulfill(res);
  });
}

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const s = createTcpServer();
    s.once("error", reject);
    s.listen(0, "127.0.0.1", () => {
      const a = s.address();
      s.close(() => (typeof a === "object" && a ? resolve(a.port) : reject(new Error("no port"))));
    });
  });
}

test("the frame loads the site origin unsandboxed and its localStorage is the artifact's own", async ({ page }) => {
  const page1 = `<p id="v"></p><script>localStorage.setItem("x", "one"); document.getElementById("v").textContent = localStorage.getItem("x");</script>`;
  const page2 = `<p id="v"></p><script>document.getElementById("v").textContent = String(localStorage.getItem("x")); localStorage.setItem("x", "two");</script>`;
  const a = (await publish(d.base, d.token, "Store one", { "index.html": page1 })).artifact;
  const b = (await publish(d.base, d.token, "Store two", { "index.html": page2 })).artifact;
  const fa = await openArtifact(page, d.base, a.id, 1);
  expect(await page.locator(".stage > iframe.frame").getAttribute("sandbox")).toBeNull();
  expect(await fa.evaluate(() => origin)).toBe(new URL(fa.url()).origin);
  await expect(fa.locator("#v")).toHaveText("one");
  const fb = await openArtifact(page, d.base, b.id, 1);
  // The other artifact's page found nothing of the first's, and wrote its own.
  await expect(fb.locator("#v")).toHaveText("null");
  expect(await fb.evaluate(() => localStorage.getItem("x"))).toBe("two");
  const again = await openArtifact(page, d.base, a.id, 1);
  expect(await again.evaluate(() => localStorage.getItem("x"))).toBe("one");
});

test("no other origin can frame a site page", async ({ page }) => {
  const { artifact } = await publish(d.base, d.token, "Not yours", { "index.html": `<p id="hi">hi</p>` });
  const site = `http://${artifact.id}.localhost:${new URL(d.base).port}`;
  // In the shell's frame the site's page loads, framed only by its own
  // pages and the shell's loopback names…
  const served = page.waitForResponse(r => r.url() === `${site}/_clax/v/1/` && r.status() === 200);
  await page.goto(`${d.base}/a/${artifact.id}`);
  await contentFrame(page, artifact.id, 1);
  const port = new URL(d.base).port;
  // Its policy names those framers first, then the site's lockdown.
  const policy = (await served).headers()["content-security-policy"];
  expect(policy.split("; ")[0]).toBe(`frame-ancestors 'self' http://localhost:${port} http://127.0.0.1:${port}`);
  expect(policy).toContain("; connect-src 'self';");
  // …but another site's frame of them is refused, whatever it asks for.
  const refused = [`${site}/`, `${site}/_clax/v/1/`, `${site}/_clax/session/start?next=%2F`];
  const shown = "/shown";
  const body = [...refused, shown].map(t => `<iframe src="${t}"></iframe>`).join("");
  const other = createServer((req, r) => { r.writeHead(200, { "content-type": "text/html" }); r.end(req.url === shown ? `<p id="hi">hi</p>` : body); });
  await new Promise<void>(r => other.listen(0, "127.0.0.1", r));
  try {
    const p = await page.context().newPage();
    await p.goto(`http://127.0.0.1:${(other.address() as AddressInfo).port}/`);
    await expect.poll(() => p.frames().length).toBe(2 + refused.length);
    const frames = p.frames().slice(1);
    await expect(frames[refused.length].locator("#hi")).toHaveText("hi");
    for (const [i, url] of refused.entries()) await expect.poll(() => frames[i].url(), url).toBe("chrome-error://chromewebdata/");
  } finally { other.close(); }
});

test("a frame whose code is refused offers the page in a tab", async ({ page }) => {
  const { artifact } = await publish(d.base, d.token, "Refused", { "index.html": `<p id="hi">hi</p>` });
  await page.route(`**/api/artifacts/${artifact.id}/site-code`, r => r.fulfill({ status: 404, contentType: "application/json", body: JSON.stringify({ error: { code: "not_found", message: "not found" } }) }));
  await page.goto(`${d.base}/a/${artifact.id}`);
  const link = page.getByRole("link", { name: "Open in a tab" });
  await expect(link).toHaveAttribute("href", `http://${artifact.id}.localhost:${new URL(d.base).port}/_clax/v/1/`);
  await expect(page.getByText("This browser would not open the page here.")).toBeVisible();
  await expect(page.locator(".stage > iframe.frame")).toHaveCount(0);
});

test("a frame whose browser keeps its cookies from a private site shows its button, then offers the page in a tab", async ({ page }) => {
  const { artifact } = await publish(d.base, d.token, "Cookies refused", { "index.html": `<p id="hi">hi</p>` });
  // As where the browser refuses the frame's cookies: the site's answers
  // reach the frame without their cookies (fetched outside the browser, so
  // its cookie store never sees them), and its requests carry none, so the
  // redemption fails and the site answers its no-cookie page.
  let redemptions = 0;
  await stripSiteCookies(page, artifact.id, () => { redemptions++; });
  await page.goto(`${d.base}/a/${artifact.id}`);
  // Refused without the viewer's activation, the frame shows its button and
  // the shell waits; a refusal falls straight through to Open in a tab,
  // while a grant retries once and ends at Open in a tab when cookies stay
  // stripped.
  const tab = page.getByRole("link", { name: "Open in a tab" });
  // A pressed button is disabled: an enabled one is a new no-cookie page's.
  const load = page.frameLocator(".stage > iframe.frame").locator("button:enabled", { hasText: "Load the page" });
  await load.click();
  await expect.poll(async () => (await tab.isVisible()) || (await load.isVisible())).toBe(true);
  if (await load.isVisible()) await load.click();
  await expect(tab).toBeVisible();
  await expect(page.getByText("This browser blocks the page's cookies inside Clax, so the page cannot open here.")).toBeVisible();
  expect(redemptions).toBeGreaterThanOrEqual(1);
  expect(redemptions).toBeLessThanOrEqual(2);
  await expect(page.locator(".stage > iframe.frame")).toHaveCount(0);
});

test("cookieless frames render hosted link-shared and world sites inline, and gate private sites", async ({ browser }) => {
  const secret = "e2e cookieless secret";
  const port = await freePort();
  const origin = `http://localhost:${port}`;
  const config = `${NO_KEY_CONFIG}[hosted]\npublic_origin = "${origin}"\nsetup_secret_env = "CLAX_E2E_SETUP_SECRET"\npublic_gallery = true\n`;
  const hosted = await startDaemon({ config, port, env: { CLAX_E2E_SETUP_SECRET: secret } });
  test.skip(hosted.port !== port, `the daemon took port ${hosted.port}, not ${port}: its public origin would not match`);
  try {
    // Set up the owner browser.
    const owner = await (await browser.newContext()).newPage();
    await owner.goto(`${origin}/setup?secret=${encodeURIComponent(secret)}`);
    await owner.getByLabel("Your name").fill("Ada");
    await owner.getByRole("button", { name: "Create the first person" }).click();
    await owner.waitForURL(`${origin}/`);

    const publicHtml = `<link rel="stylesheet" href="style.css"><p id="hi">public inline</p><p id="who"></p><p id="part"></p><script>
      fetch("/_clax/api/whoami").then(r => r.json()).then(w => { document.getElementById("who").textContent = w.kind + ":" + w.level; });
      fetch("/_clax/v/1/partial.html", { headers: { accept: "text/html" } }).then(r => r.text()).then(t => { document.getElementById("part").textContent = t; });
    </script>`;
    const worldHtml = `<p id="hi">world inline</p><p id="who"></p><script>
      fetch("/_clax/api/whoami").then(r => r.json()).then(w => { document.getElementById("who").textContent = w.kind; });
    </script>`;
    const pubArt = (await publish(hosted.base, hosted.token, "Public clax", {
      "index.html": publicHtml,
      "style.css": "#hi { color: rgb(1, 2, 3); }",
      "partial.html": "partial-ok",
    })).artifact;
    const worldArt = (await publish(hosted.base, hosted.token, "World clax", { "index.html": worldHtml })).artifact;
    const privArt = (await publish(hosted.base, hosted.token, "Private clax", { "index.html": `<p id="hi">top secret</p>` })).artifact;

    // Share Public clax by link (listed=true, site_access stays "private")
    // and open World clax to the world (link_access stays null).
    const pubShare = await owner.request.put(`${origin}/api/hosted/artifacts/${pubArt.id}/link`, {
      headers: { origin },
      data: { access: "viewer", listed: true },
    });
    expect(pubShare.status()).toBe(200);
    const worldPatch = await owner.request.patch(`${origin}/api/artifacts/${worldArt.id}`, {
      headers: { origin },
      data: { site_access: "world" },
    });
    expect(worldPatch.status()).toBe(200);

    // 1. Signed-out visitor on a cookie-blocking browser opens Public clax:
    // renders inline with CSS, HTML partial fetch, whoami, and bridge greeting.
    const visitor = await (await browser.newContext()).newPage();
    await stripSiteCookies(visitor, pubArt.id);
    await visitor.goto(`${origin}/a/${pubArt.id}`);
    const pf = await contentFrame(visitor, pubArt.id, 1);
    await expect(pf.locator("#hi")).toHaveText("public inline");
    await expect(pf.locator("#hi")).toHaveCSS("color", "rgb(1, 2, 3)");
    await expect(pf.locator("#who")).toHaveText("link:public");
    await expect(pf.locator("#part")).toContainText("partial-ok");
    await expect(visitor.getByRole("link", { name: "Open in a tab" })).toHaveCount(0);
    await expect(pf.locator("button", { hasText: "Load the page" })).toHaveCount(0);

    // 2. Signed-in owner on a cookie-blocking browser opens World clax:
    // renders inline without Open in a tab.
    await stripSiteCookies(owner, worldArt.id);
    await owner.goto(`${origin}/a/${worldArt.id}`);
    const wf = await contentFrame(owner, worldArt.id, 1);
    await expect(wf.locator("#hi")).toHaveText("world inline");
    await expect(wf.locator("#who")).toHaveText("visitor");
    await expect(owner.getByRole("link", { name: "Open in a tab" })).toHaveCount(0);

    // 3. Private clax with cookies stripped never leaks content and falls back
    // through the Load the page button to the cookie-blocked tab notice.
    await stripSiteCookies(owner, privArt.id);
    await owner.goto(`${origin}/a/${privArt.id}`);
    const privFrame = owner.frameLocator(".stage > iframe.frame");
    const loadBtn = privFrame.locator("button:enabled", { hasText: "Load the page" });
    await expect(loadBtn).toBeVisible();
    await expect(privFrame.locator("#hi")).toHaveCount(0);
    await loadBtn.click();
    const tab = owner.getByRole("link", { name: "Open in a tab" });
    await expect.poll(async () => (await tab.isVisible()) || (await loadBtn.isVisible())).toBe(true);
    if (await loadBtn.isVisible()) await loadBtn.click();
    await expect(tab).toBeVisible();
    await expect(owner.getByText("This browser blocks the page's cookies inside Clax, so the page cannot open here.")).toBeVisible();

    // 4. Revoking Public clax's link immediately stops cookieless serving.
    const revoke = await owner.request.put(`${origin}/api/hosted/artifacts/${pubArt.id}/link`, {
      headers: { origin },
      data: { access: null },
    });
    expect(revoke.status()).toBe(200);
    await stripSiteCookies(owner, pubArt.id);
    await owner.goto(`${origin}/a/${pubArt.id}`);
    const revFrame = owner.frameLocator(".stage > iframe.frame");
    await expect(revFrame.locator("button:enabled", { hasText: "Load the page" })).toBeVisible();
    await expect(revFrame.locator("#hi")).toHaveCount(0);

    await visitor.context().close();
    await owner.context().close();
  } finally {
    await hosted.stop();
  }
});
