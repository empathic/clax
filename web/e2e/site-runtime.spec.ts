import type { Page, Request } from "@playwright/test";
import { test, expect, type Daemon, CONTRACT, api, asStranger, openArtifact, publishWith } from "./fixtures";
import { ownerCookie } from "./questions-helpers";

// The page runtime on the artifact's own origin (docs/contract.md, `/_clax/api/`):
// the bridge reads and writes through its site, framed or top-level, and
// never through the public origin's `/api/`.

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const GUESTBOOK = `<!doctype html><html><head><title>Guestbook</title></head><body>
<input id="text"><button id="sign">Sign</button>
<pre id="me">waiting</pre><pre id="read"></pre><pre id="list">waiting</pre><pre id="err"></pre>
<script>
(async () => {
  const { db, user } = clax;
  const [hasDb, hasUser] = await Promise.all([db.available, user.available]);
  document.getElementById("me").textContent = JSON.stringify({ db: hasDb, id: hasUser && await user.id(), owner: hasUser && await user.isOwner() });
  if (!hasDb) return;
  const fail = e => { document.getElementById("err").textContent = e.code; };
  db.collection("data/guestbook/entries").orderBy("n").onSnapshot(s => {
    document.getElementById("list").textContent = s.docs.map(x => x.data().text).join(",");
  }, fail);
  document.getElementById("sign").onclick = async () => {
    const text = document.getElementById("text").value;
    try {
      await db.doc("data/guestbook/entries/" + text).set({ text, n: Date.now() });
      document.getElementById("read").textContent = (await db.doc("data/guestbook/entries/" + text).get()).data().text;
      // Nothing outside the rule that names the public level.
      await db.doc("tasks/t1").set({ x: 1 }).catch(fail);
    } catch (e) { fail(e); }
  };
})();
</script></body></html>`;

/** `artifact`'s site address on this daemon. */
const siteOf = (id: string) => `http://${id}.localhost:${d.port}`;

/** Every request `page` makes, as `METHOD URL`. */
function requests(page: Page): string[] {
  const seen: string[] = [];
  page.on("request", (r: Request) => { seen.push(`${r.method()} ${r.url()}`); });
  return seen;
}

test("a world-open site opened top-level writes and reads its db", async ({ browser }) => {
  const { artifact } = await publishWith(d.base, d.token, "World guestbook", GUESTBOOK, {
    db: { rules: [{ path: "data/guestbook", read: "public", write: "public" }] },
    user: {},
  }, CONTRACT);
  // Opened to the world by the owner in their browser: with the token alone,
  // while an agent session of another test is live, it would wait for a
  // browser confirmation (202 confirmation_pending) and stay private.
  const opened = await fetch(`${d.base}/api/artifacts/${artifact.id}`, {
    method: "PATCH", headers: { cookie: ownerCookie(d.base), origin: d.base, "content-type": "application/json" },
    body: JSON.stringify({ site_access: "world" }),
  });
  expect(opened.status, await opened.text()).toBe(200);
  const site = siteOf(artifact.id);

  // A stranger: a browser with no cookie of this daemon at all (the
  // fixture's browser signs every context it opens in as the owner's).
  const ctx = await browser.newContext();
  await asStranger(ctx);
  const page = await ctx.newPage();
  const seen = requests(page);
  await page.goto(`${site}/`);
  await expect(page.locator("#me")).not.toHaveText("waiting");
  const me = JSON.parse((await page.locator("#me").textContent())!);
  expect(me).toMatchObject({ db: true, owner: false });
  expect(me.id).toMatch(/^v_[0-9a-f]{22}$/);
  await expect(page.locator("#list")).toHaveText("");
  await page.locator("#text").fill("ada");
  await page.locator("#sign").click();
  await expect(page.locator("#read")).toHaveText("ada");
  await expect(page.locator("#list")).toHaveText("ada");
  // The default rules grant a visitor nothing elsewhere.
  await expect(page.locator("#err")).toHaveText("invalid_argument");

  // Another stranger reads what the first wrote, under a visitor ID of their own.
  const otherCtx = await browser.newContext();
  await asStranger(otherCtx);
  const other = await otherCtx.newPage();
  await other.goto(`${site}/`);
  await expect(other.locator("#list")).toHaveText("ada");
  await expect(other.locator("#me")).not.toHaveText("waiting");
  const them = JSON.parse((await other.locator("#me").textContent())!);
  expect(them.id).toMatch(/^v_/);
  expect(them.id).not.toBe(me.id);

  // Every runtime call went to the site's own /_clax/api/, none to the public origin.
  const runtime = seen.filter(r => r.includes("/_clax/api/"));
  expect(runtime.length).toBeGreaterThan(0);
  expect(runtime.every(r => r.split(" ")[1].startsWith(`${site}/_clax/api/`))).toBe(true);
  expect(seen.filter(r => r.includes("/api/artifacts/"))).toEqual([]);
  expect(seen.filter(r => r.split(" ")[1].startsWith(`${d.base}/`))).toEqual([]);
  await ctx.close();
  await other.context().close();
});

// The shell frames each site through a site code (POST
// /api/artifacts/<id>/site-code, /_clax/session/start).
test("a private site framed in the shell reads its db through its own origin", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Private guestbook", GUESTBOOK, { db: {}, user: {} }, CONTRACT);
  await api(d.base, d.token, `/api/artifacts/${artifact.id}/docs/data/guestbook/entries/grace`, { method: "PUT", body: JSON.stringify({ data: { text: "grace", n: 1 } }) });
  const site = siteOf(artifact.id);
  const fromFrame: string[] = [];
  page.on("request", r => {
    const f = r.frame();
    if (f !== page.mainFrame() && f.url().startsWith(site)) fromFrame.push(`${r.method()} ${r.url()}`);
  });
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  await expect(frame.locator("#list")).toHaveText("grace");
  expect(JSON.parse((await frame.locator("#me").textContent())!)).toMatchObject({ db: true, owner: true });
  await frame.locator("#text").fill("hopper");
  await frame.locator("#sign").click();
  await expect(frame.locator("#read")).toHaveText("hopper");
  await expect(frame.locator("#list")).toHaveText("grace,hopper");
  // The frame's runtime calls are its site's; it never reaches the public origin's /api/.
  expect(fromFrame.some(r => r.includes(`${site}/_clax/api/docs`))).toBe(true);
  expect(fromFrame.filter(r => r.includes(`${d.base}/api/`) || r.includes("/api/artifacts/"))).toEqual([]);
});
