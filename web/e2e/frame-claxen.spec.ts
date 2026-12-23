// One clax framing another (docs/contract.md, "Framing other claxen"): a
// clax (A) frames another (B) exactly when A's approved `frame.sites` names
// B and B's `frame.share` names A (or `"*"`), now. Only B's live root
// renders there; the bridge in it behaves as top-level.
import type { Frame, Page } from "@playwright/test";
import { test, expect, type Daemon, CONTRACT, api, approve, contentFrame, frameAt, openArtifact, publish, publishAs, registerSession, streamLive } from "./fixtures";
import { ownerCookie } from "./questions-helpers";
import { walkthroughShot } from "./walkthrough";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

/** Artifact `id`'s site origin on this daemon. */
const siteOf = (id: string) => `http://${id}.localhost:${d.port}`;

/** A `clax.json` declaring `capabilities`. */
const manifest = (capabilities: Record<string, unknown>) => JSON.stringify({ contract: CONTRACT, capabilities });

/** The framed page: it reads and writes its own documents as a world
 * visitor, says whether a shell capability is there, and then tells its
 * parent it is done (after anything its bridge could have posted first). */
const FRAMED = `<!doctype html><html><head><title>Framed</title></head><body style="font-family:system-ui,sans-serif">
<h2>Framed page</h2>
<p id="ok">waiting</p>
<script>
const ok = document.getElementById("ok");
ok.textContent = "started " + typeof window.clax;
(async () => {
  const net = await clax.net.available;
  ok.textContent = "net " + net;
  const db = await clax.db.available;
  ok.textContent = "db " + db;
  let v = null;
  if (db) { await clax.db.doc("data/f/e/x").set({ n: 1 }); v = (await clax.db.doc("data/f/e/x").get()).data().n; }
  document.getElementById("ok").textContent = JSON.stringify({ net, db, v });
  parent.postMessage({ type: "e2e-done" }, "*");
})().catch(e => { ok.textContent = "failed: " + e; });
</script></body></html>`;

const FRAMED_DB = { db: { rules: [{ path: "data/f", read: "public", write: "public" }] }, net: { hosts: ["example.com"] } };

/** The framing page: it frames `src` in a frame named `b`, and keeps what
 * that frame posts it (the shell's messages to its own bridge aside) and
 * what its policy refuses. */
const framing = (src: string) => `<!doctype html><html><head><title>Framing</title></head><body style="font-family:system-ui,sans-serif">
<h1>Embedder</h1>
<script>
window.heard = []; addEventListener("message", e => { if (e.source === document.querySelector("iframe").contentWindow) heard.push(e.data && e.data.type); });
window.refused = []; document.addEventListener("securitypolicyviolation", e => { refused.push(e.effectiveDirective + " " + e.blockedURI); });
</script>
<iframe name="b" src="${src}" style="width:600px;height:300px;border:2px solid #8a8a8a;border-radius:6px"></iframe>
</body></html>`;

/** A world-open clax declaring `capabilities`, its page `html`. */
async function worldClax(title: string, html: string, capabilities: Record<string, unknown>, sid?: string): Promise<string> {
  const files = { "index.html": html, "clax.json": manifest(capabilities) };
  const { artifact } = sid ? await publishAs(d.base, d.token, sid, title, files) : await publish(d.base, d.token, title, files);
  const opened = await fetch(`${d.base}/api/artifacts/${artifact.id}`, {
    method: "PATCH", headers: { cookie: ownerCookie(d.base), origin: d.base, "content-type": "application/json" },
    body: JSON.stringify({ site_access: "world" }),
  });
  expect(opened.status, await opened.text()).toBe(200);
  return artifact.id;
}

/** Version `n + 1` of `id`, titled `title`: page `html`, declaring `capabilities`. */
async function nextVersion(title: string, id: string, n: number, html: string, capabilities: Record<string, unknown>) {
  await publish(d.base, d.token, title, { "index.html": html, "clax.json": manifest(capabilities) }, n, id);
}

/** A clax with one version and nothing declared: its ID, for others to name. */
async function placeholder(title: string): Promise<string> {
  return (await publish(d.base, d.token, title, { "index.html": "<p>soon</p>" })).artifact.id;
}

/** The frame named `b` inside the shell's frame of `a`'s version `n`. */
async function framedIn(page: Page, a: string, n: number): Promise<{ outer: Frame; inner: () => Frame | null }> {
  // Off the shell first, to a fresh view of A. A test that makes the open
  // shell reload itself (a withdrawal) waits for that reload before this.
  await page.goto("about:blank");
  const outer = await openArtifact(page, d.base, a, n);
  return { outer, inner: () => outer.childFrames().find(f => f.name() === "b") ?? null };
}

/** Navigates the frame named `b` in `outer` to `url`. */
const navigate = (outer: Frame, url: string) => outer.evaluate(u => { document.querySelector("iframe")!.src = u; }, url);

/** The URL a refused frame shows. */
const REFUSED = "chrome-error://chromewebdata/";

test("an approved clax frames a world-open clax that shares to it, and the framed page's runtime works on its own", async ({ page }) => {
  const a = await placeholder("Embedder");
  const b = await worldClax("Shared to A", FRAMED, { ...FRAMED_DB, frame: { share: [a] } });
  // Its `net` approved: in the shell it would have it.
  await approve(d.base, d.token, b);
  await nextVersion("Embedder", a, 1, framing(`${siteOf(b)}/`), { frame: { sites: [b] } });
  await approve(d.base, d.token, a);
  const { outer } = await framedIn(page, a, 2);
  const inner = await frameAt(page, new RegExp(`^${siteOf(b)}/$`));
  // Its own documents as a visitor; no shell, so no net, at once.
  await expect(inner.locator("#ok")).toHaveText(JSON.stringify({ net: false, db: true, v: 1 }));
  // The parent heard its page's own message alone: no hello, nothing else.
  await expect.poll(() => outer.evaluate(() => (window as unknown as { heard: string[] }).heard)).toContain("e2e-done");
  expect(await outer.evaluate(() => (window as unknown as { heard: string[] }).heard)).toEqual(["e2e-done"]);
  expect(await outer.evaluate(() => (window as unknown as { refused: string[] }).refused)).toEqual([]);
  await walkthroughShot(page, "framed-clax");
  // A page it lacks shows the 404 in the frame, and `/index.html` goes on to its root.
  await navigate(outer, `${siteOf(b)}/missing.html`);
  const missing = await frameAt(page, new RegExp(`^${siteOf(b)}/missing\\.html$`));
  await expect(missing.locator("body")).toContainText("not_found");
  await navigate(outer, `${siteOf(b)}/index.html`);
  await expect.poll(() => outer.childFrames()[0]?.url()).toBe(`${siteOf(b)}/`);
  await expect(outer.childFrames()[0].locator("#ok")).toHaveText(/"db":true/);
});

test("a share to any site frames; without a share, and outside the live root, a frame is refused", async ({ page }) => {
  const s = await registerSession(d.base, d.token, "claude", `frame-${Math.random().toString(36).slice(2)}`);
  const anyone = await worldClax("Shared to anyone", FRAMED, { ...FRAMED_DB, frame: { share: "*" } }, s.id);
  const none = await worldClax("Shared to no one", FRAMED, FRAMED_DB);
  const a = await placeholder("Embedder");
  await nextVersion("Embedder", a, 1, framing(`${siteOf(anyone)}/`), { frame: { sites: [anyone, none] } });
  await approve(d.base, d.token, a);
  // A draft of the shared clax, as its agent writes one.
  await api(d.base, d.token, `/api/sessions/${s.id}/drafts/${anyone}`, { method: "PUT", body: JSON.stringify({ files: { "index.html": { content: FRAMED, encoding: "utf8" } } }) });
  const draft = (await api(d.base, d.token, `/api/artifacts/${anyone}/drafts`)).drafts[0] as { agent: string; token: string };
  const { outer, inner } = await framedIn(page, a, 2);
  const shown = await frameAt(page, new RegExp(`^${siteOf(anyone)}/$`));
  await expect(shown.locator("#ok")).toHaveText(/"db":true/);
  // Approved by A, but not shared to it: B's own header refuses.
  for (const url of [
    `${siteOf(none)}/`,
    `${siteOf(anyone)}/_clax/v/1/`,
    `${siteOf(anyone)}/_clax/draft/${draft.agent}/${draft.token}/`,
  ]) {
    const served = page.waitForResponse(r => r.url() === url);
    await navigate(outer, url);
    // It was served (a draft and a version exist), and refused in the frame.
    expect((await served).status(), url).toBe(200);
    await expect.poll(() => inner()?.url(), url).toBe(REFUSED);
  }
  expect(await outer.evaluate(() => (window as unknown as { heard: string[] }).heard)).toEqual(["e2e-done"]);
});

test("without the approval, after it is withdrawn, and once the share is dropped, the next navigation is refused", async ({ page }) => {
  const a = await placeholder("Embedder");
  const b = await worldClax("Shared to A", FRAMED, { ...FRAMED_DB, frame: { share: [a] } });
  await nextVersion("Embedder", a, 1, framing(`${siteOf(b)}/`), { frame: { sites: [b] } });
  const refusedBySrc = async (outer: Frame) => {
    const site = siteOf(b);
    await expect.poll(() => outer.evaluate(o => (window as unknown as { refused: string[] }).refused.some(r => r.startsWith(`frame-src ${o}`)), site)).toBe(true);
  };
  // Waiting for approval: A's own policy frames nothing of B.
  let at = await framedIn(page, a, 2);
  await refusedBySrc(at.outer);
  // Approved: it renders. The open shell, which approved nothing, only offers Reload.
  await approve(d.base, d.token, a);
  at = await framedIn(page, a, 2);
  await expect((await frameAt(page, new RegExp(`^${siteOf(b)}/$`))).locator("#ok")).toHaveText(/"db":true/);
  // Withdrawn: the open shell reloads itself at once; once it has, A's
  // page, opened again, is refused B. (Leaving while that reload is in
  // flight races it: the reload can win over this test's navigation.)
  await page.waitForLoadState("load");
  const reloaded = page.waitForEvent("load");
  await api(d.base, d.token, `/api/artifacts/${a}/capability-approval/frame`, { method: "DELETE" });
  await reloaded;
  at = await framedIn(page, a, 2);
  await refusedBySrc(at.outer);
  // Approved again (the open shell, which approved nothing, only offers
  // Reload), then B's next version drops the share: refused by B.
  await approve(d.base, d.token, a);
  at = await framedIn(page, a, 2);
  await expect((await frameAt(page, new RegExp(`^${siteOf(b)}/$`))).locator("#ok")).toHaveText(/"db":true/);
  await nextVersion("Shared to A", b, 1, FRAMED, FRAMED_DB);
  await navigate(at.outer, `${siteOf(b)}/`);
  await expect.poll(() => at.inner()?.url()).toBe(REFUSED);
});

test("a withdrawal reaches a shell that is open on the framing page: it reloads itself, and the framed clax is refused", async ({ page }) => {
  const a = await placeholder("Embedder");
  const b = await worldClax("Shared to A", FRAMED, { ...FRAMED_DB, frame: { share: [a] } });
  await nextVersion("Embedder", a, 1, framing(`${siteOf(b)}/`), { frame: { sites: [b] } });
  await approve(d.base, d.token, a);
  const { outer } = await framedIn(page, a, 2);
  await expect((await frameAt(page, new RegExp(`^${siteOf(b)}/$`))).locator("#ok")).toHaveText(/"db":true/);
  await streamLive(page);
  await page.waitForLoadState("load");
  // The shell's own reload, heard as its document loading again: this test navigates nowhere.
  const reloaded = page.waitForEvent("load");
  await api(d.base, d.token, `/api/artifacts/${a}/capability-approval/frame`, { method: "DELETE" });
  await reloaded;
  expect(new URL(page.url()).pathname).toBe(`/a/${a}`);
  const again = await contentFrame(page, a, 2);
  expect(again).not.toBe(outer);
  // A's page, served again, has B out of its frame-src.
  await expect.poll(() => again.evaluate(o => (window as unknown as { refused: string[] }).refused.some(r => r.startsWith(`frame-src ${o}`)), siteOf(b))).toBe(true);
});

/** A private clax's page: it says who its runtime knows the viewer as. */
const PRIVATE = `<!doctype html><html><head><title>Private</title></head><body style="font-family:system-ui,sans-serif">
<h2>Private page</h2>
<p id="me">waiting</p>
<script>
(async () => {
  const has = await clax.user.available;
  document.getElementById("me").textContent = JSON.stringify({ id: has && await clax.user.id(), owner: has && await clax.user.isOwner() });
})();
</script></body></html>`;

test("a private clax framed by an approved clax it shares to signs in through a tab, and is refused once the share is dropped", async ({ page }) => {
  const a = await placeholder("Embedder");
  const b = (await publish(d.base, d.token, "Private shared to A", { "index.html": PRIVATE, "clax.json": manifest({ frame: { share: [a] } }) })).artifact.id;
  await nextVersion("Embedder", a, 1, framing(`${siteOf(b)}/`), { frame: { sites: [b] } });
  await approve(d.base, d.token, a);
  const { outer, inner } = await framedIn(page, a, 2);
  // No session in the frame: the sign-in page, which says nothing of B.
  const signin = await frameAt(page, new RegExp(`^${siteOf(b)}/$`));
  const button = signin.getByRole("button", { name: "Sign in to view" });
  await expect(button).toBeVisible();
  await expect(signin.getByRole("link", { name: "Open in a tab" })).toHaveAttribute("target", "_blank");
  await expect(signin.locator("body")).not.toContainText("Private shared to A");
  await walkthroughShot(page, "frame-sign-in");
  // The click opens the public host's sign-in in a tab, which hands the
  // code back to the frame and closes once the frame acknowledges it.
  const popup = page.waitForEvent("popup");
  const opened = page.context().waitForEvent("request", r => r.url().includes("/site-signin?"));
  await button.click();
  const tab = await popup;
  const address = (await opened).url();
  await expect.poll(() => tab.isClosed()).toBe(true);
  // The frame redeemed it: B renders signed in, its runtime knowing the
  // viewer (the local owner, who has no viewer ID).
  await expect.poll(() => inner()?.locator("#me").textContent().catch(() => null)).toBe(JSON.stringify({ id: null, owner: true }));
  expect(inner()?.url()).toBe(`${siteOf(b)}/`);
  await walkthroughShot(page, "frame-signed-in");
  // The same address opened from a page of another origin (A's) ends on
  // the hand-back page, which posts that page nothing and, unacknowledged,
  // stays open on its text: whether it closes says nothing to A.
  const strayPopup = page.waitForEvent("popup");
  await outer.evaluate(u => { window.open(u, "_blank"); }, address);
  const stray = await strayPopup;
  await expect(stray.getByText("Sign-in done. Return to the page you came from.")).toBeVisible();
  // Its script has run: the code is out of its address.
  await expect(stray).toHaveURL(`${siteOf(b)}/_clax/session/hand-back`);
  expect(stray.isClosed()).toBe(false);
  await stray.close();
  // B's next version drops the share: its next navigation is refused,
  // whatever cookie the frame holds.
  await nextVersion("Private shared to A", b, 1, PRIVATE, {});
  await navigate(outer, `${siteOf(b)}/`);
  await expect.poll(() => inner()?.url()).toBe(REFUSED);
});
