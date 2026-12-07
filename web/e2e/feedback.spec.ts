// clax.dev reports problems with itself (spec 2026-10-29-feedback-loop
// §10): a hosted daemon configured with no `[feedback]` makes its own queue
// (the owner's, for its public origin) and service grant the first time a
// person's shell asks, and the shell loads the overlay from the instance
// and mints reporter tokens through its own backend route. The owner opens
// the header's feedback menu, starts a report with the shortcut, files the
// visible page, and the report carries their public ID and the shell's
// context; the badge on the menu follows a proposed fix; the queue is on
// the owner's Queues page. A connected person, with no flag of any kind,
// gets the menu too, from the same queue. No Content Security Policy
// violation is reported on the way.
import type { Page } from "@playwright/test";
import type { Lease, Report, ReportPage } from "../sdk/src/types";
import { expect, publishAs, registerSession, test } from "./fixtures";
import { hostedDaemon, memberOf, ownerOf } from "./hosted-helpers";

/** Keeps every CSP violation `page` reports in `window.cspViolations`. */
async function watchCsp(page: Page) {
  await page.addInitScript(() => {
    (window as unknown as { cspViolations: string[] }).cspViolations = [];
    document.addEventListener("securitypolicyviolation", e => {
      (window as unknown as { cspViolations: string[] }).cspViolations.push(`${e.violatedDirective} ${e.blockedURI}`);
    });
  });
}
const cspViolations = (p: Page) => p.evaluate(() => (window as unknown as { cspViolations: string[] }).cspViolations);

/** `page`'s `fetch` of `path` (same origin, its session), answering status and JSON. */
const call = (page: Page, method: string, path: string, body?: unknown) => page.evaluate(async ([m, p, b]) => {
  const r = await fetch(p, { method: m, headers: b === undefined ? {} : { "content-type": "application/json" }, body: b === undefined ? undefined : JSON.stringify(b) });
  const text = await r.text();
  return { status: r.status, json: text ? JSON.parse(text) : null };
}, [method, path, body] as const);

test("on a hosted instance with nothing configured everyone files a report about Clax from its shell; the menu's badge follows the fix", async ({ browser }) => {
  const { d, origin } = await hostedDaemon();
  try {
    const owner = await ownerOf(browser, origin);
    const agentToken = await call(owner, "POST", "/api/hosted/agent-tokens", { label: "triage" });
    expect(agentToken.status).toBeLessThan(300);
    const auth = { authorization: `Bearer ${agentToken.json.token}` };
    const agent = async <T>(method: string, path: string, body?: unknown): Promise<T> => {
      const r = await fetch(`${origin}${path}`, { method, headers: { ...auth, ...(body === undefined ? {} : { "content-type": "application/json" }) }, body: body === undefined ? undefined : JSON.stringify(body) });
      const text = await r.text();
      expect(r.status, `${method} ${path}: ${text}`).toBeLessThan(300);
      return JSON.parse(text) as T;
    };
    const sessions = await agent<{ session: { id: string }; session_secret?: string }>("POST", "/api/sessions", { harness: "claude", harness_session_id: `e2e-feedback-${Math.random().toString(36).slice(2)}`, cwd: "/tmp" });
    Object.assign(auth, { "x-clax-session": sessions.session.id }, sessions.session_secret ? { "x-clax-session-secret": sessions.session_secret } : {});

    await watchCsp(owner);
    // The instance is the shell's own origin: the overlay's same-origin
    // reads (the badge, the reports) carry no `Origin`, and none is refused.
    const refused: string[] = [];
    owner.on("response", r => { if (r.url().includes("/reporter/") && r.status() >= 400) refused.push(`${r.status()} ${new URL(r.url()).pathname}`); });
    const requests: string[] = [];
    owner.on("request", r => { requests.push(new URL(r.url()).pathname); });
    await owner.goto(`${origin}/`);
    const menuButton = owner.getByRole("button", { name: /^Feedback/ });
    await expect(menuButton).toBeVisible();
    // The config route's answer is in the page's bootstrap block: the shell asks nothing for it.
    expect(requests).not.toContain("/_app/feedback/config");
    expect(JSON.parse((await owner.locator("#clax-boot").textContent()) ?? "{}").feedback).toMatchObject({ enabled: true });
    expect(requests).toContain("/_clax/overlay.js");

    // The instance's own queue, made as the shell asked: the owner's, for the
    // public origin, on their Queues page.
    const config = (await call(owner, "GET", "/_app/feedback/config")).json;
    expect(config).toMatchObject({ enabled: true, instance: origin });
    const qid = config.queue as string;
    expect((await call(owner, "GET", "/api/queues")).json.queues).toMatchObject([{ id: qid, name: "clax-feedback", role: "admin", origins: [origin], reporters_see: "own" }]);

    // The menu names the shortcut; the shortcut starts a report.
    await menuButton.click();
    const report = owner.getByRole("menuitem", { name: "Report a problem" });
    await expect(report).toBeVisible();
    await expect(report).toHaveAttribute("aria-keyshortcuts", "F");
    await expect(report.locator("kbd")).toHaveText("F");
    await owner.keyboard.press("Escape");
    await expect(report).toHaveCount(0);
    // Typed into the search box, F is the field's.
    const search = owner.getByRole("searchbox", { name: "Search artifacts" });
    await search.focus();
    await owner.keyboard.press("f");
    await expect(search).toHaveValue("f");
    const bar = owner.getByRole("toolbar", { name: "Capture" });
    await expect(bar).toHaveCount(0);
    await search.fill("");
    await owner.evaluate(() => { (document.activeElement as HTMLElement | null)?.blur(); });
    await owner.keyboard.press("f");
    await expect(bar).toBeVisible();
    await owner.keyboard.press("s");
    const composer = owner.getByRole("form", { name: "New report" });
    await expect(composer.getByRole("img", { name: "Screenshot of the page" })).toBeVisible();
    await composer.getByRole("textbox", { name: "Report" }).fill("The gallery's tag bar overlaps the first card.");
    await composer.getByRole("button", { name: "Send" }).click();
    await expect(owner.getByRole("status", { name: "Filed" })).toBeVisible();

    // The report: the owner's public ID, the shell's release, flags and view.
    const me = await call(owner, "GET", "/api/viewers/me");
    const listed = await agent<ReportPage>("GET", `/api/queues/${qid}/reports`);
    expect(listed.reports).toHaveLength(1);
    const id = listed.reports[0].id;
    const filed = (await agent<{ report: Report }>("GET", `/api/queues/${qid}/reports/${id}`)).report;
    const health = await (await fetch(`${origin}/healthz`)).json() as { version: string };
    expect(filed.reporter_id).toBe(me.json.viewer.public_id);
    expect(filed.context).toMatchObject({
      v: 1,
      release: { version: health.version, channel: "dev" },
      flags: { claxbot: true, claxbot_unenforced: false },
      app: { repo: "https://github.com/empathic/clax", view: "gallery", artifact: null },
      capture: { mode: "screen" },
      environment: { url: `${origin}/` },
    });

    // A fix proposed: the menu's button and My reports show it.
    const lease = await agent<Lease>("POST", `/api/queues/${qid}/reports/${id}/claim`);
    await agent("POST", `/api/queues/${qid}/reports/${id}/fix`, { summary: "The tag bar wraps above the grid now.", verify_url: `${origin}/`, fence: lease.fence });
    // Focus asks the overlay for the badge at once; a focus heard while an
    // earlier load is in flight is answered by that load, which may predate
    // the fix, so focus is repeated until a badge answer counts it.
    for (;;) {
      const answer = owner.waitForResponse(r => /\/reporter\/badge$/.test(new URL(r.url()).pathname));
      await owner.evaluate(() => { window.dispatchEvent(new Event("focus")); });
      const badge = await (await answer).json() as { waiting: number };
      if (badge.waiting === 1) break;
    }
    await expect(menuButton).toHaveAccessibleName("Feedback: 1 report waits on you");
    await menuButton.click();
    await owner.getByRole("menuitem", { name: "My reports: 1 report waits on you" }).click();
    const panel = owner.getByRole("region", { name: "Your reports" });
    await expect(panel.getByRole("region", { name: "Fix waiting for your check" })).toContainText("The tag bar wraps above the grid now.");

    // The shell's policy restricts no style or script source and the shell
    // sets its type in system faces, so the overlay needs no `nonce`, and
    // mounting and clipping trip nothing.
    expect(await cspViolations(owner)).toEqual([]);
    expect(refused).toEqual([]);

    // A connected person no admin has touched: the menu, on the same queue.
    const ben = await memberOf(browser, owner, origin, "Ben", []);
    await ben.goto(`${origin}/`);
    await expect(ben.getByRole("button", { name: /^Feedback/ })).toBeVisible();
    expect((await call(ben, "GET", "/_app/feedback/config")).json).toMatchObject({ enabled: true, instance: origin, queue: qid });
    expect((await call(owner, "GET", "/api/queues")).json.queues).toHaveLength(1);
  } finally {
    await d.stop();
  }
});

test("on a local daemon with nothing configured the owner reports problems on localhost and 127.0.0.1 without phoning home", async ({ page, freshDaemon: d }) => {
  const ipOrigin = `http://127.0.0.1:${d.port}`;
  const session = await registerSession(d.base, d.token, "claude", "local-feedback");
  const auth: Record<string, string> = {
    authorization: `Bearer ${d.token}`,
    "x-clax-channel": "agent",
    "x-clax-session": session.id,
  };
  const agent = async <T>(method: string, path: string, body?: unknown): Promise<T> => {
    const r = await fetch(`${d.base}${path}`, {
      method,
      headers: { ...auth, ...(body === undefined ? {} : { "content-type": "application/json" }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await r.text();
    expect(r.status, `${method} ${path}: ${text}`).toBeLessThan(300);
    return JSON.parse(text) as T;
  };
  const pub = await publishAs(d.base, d.token, session.id, "Local report check", {
    "index.html": "<main><h1>Local artifact</h1><button id=\"go\" type=\"button\">Go</button></main>",
  });
  const aid = pub.artifact.id;

  await watchCsp(page);
  const origins = new Set<string>();
  const refused: string[] = [];
  page.on("request", r => {
    const u = new URL(r.url());
    if (u.protocol === "http:" || u.protocol === "https:") origins.add(u.origin);
  });
  page.on("response", r => {
    if (r.url().includes("/reporter/") && r.status() >= 400) refused.push(`${r.status()} ${new URL(r.url()).pathname}`);
  });

  // 1. Gallery on localhost: FeedbackMenu appears with zero [feedback] config.
  await page.goto(`${d.base}/`);
  const menuButton = page.getByRole("button", { name: /^Feedback/ });
  await expect(menuButton).toBeVisible();
  const config = (await call(page, "GET", "/_app/feedback/config")).json;
  expect(config).toMatchObject({ enabled: true, instance: d.base, context: { release: { channel: "dev" } } });
  const qid = config.queue as string;
  expect((await call(page, "GET", "/api/queues")).json.queues).toMatchObject([
    { id: qid, name: "clax-feedback", role: "admin", origins: [d.base], reporters_see: "own" },
  ]);

  // Press F, pick an element (default capture mode), fill and send a report.
  await page.keyboard.press("f");
  const bar = page.getByRole("toolbar", { name: "Capture" });
  await expect(bar).toBeVisible();
  await page.locator(".gbar h1").click();
  const composer = page.getByRole("form", { name: "New report" });
  await expect(composer.getByRole("img", { name: "Screenshot of the picked part of the page" })).toBeVisible();
  await composer.getByRole("textbox", { name: "Report" }).fill("Local gallery header spacing looks tight.");
  await composer.getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("status", { name: "Filed" })).toBeVisible();

  // Agent sees the report with channel "dev" and a clip PNG, claims and proposes a fix.
  const listed = await agent<ReportPage>("GET", `/api/queues/${qid}/reports`);
  expect(listed.reports).toHaveLength(1);
  const rid = listed.reports[0].id;
  const filed = (await agent<{ report: Report }>("GET", `/api/queues/${qid}/reports/${rid}`)).report;
  expect(filed.context).toMatchObject({
    v: 1,
    release: { channel: "dev" },
    app: { repo: "https://github.com/empathic/clax", view: "gallery", artifact: null },
  });
  expect(filed.has_clip).toBe(true);
  const clipRes = await fetch(`${d.base}/api/queues/${qid}/reports/${rid}/clip`, { headers: auth });
  expect(clipRes.status).toBe(200);
  expect(clipRes.headers.get("content-type")).toContain("image/png");

  const lease = await agent<Lease>("POST", `/api/queues/${qid}/reports/${rid}/claim`);
  await agent("POST", `/api/queues/${qid}/reports/${rid}/fix`, {
    summary: "Adjusted local header spacing.",
    verify_url: `${d.base}/`,
    fence: lease.fence,
  });
  for (;;) {
    const answer = page.waitForResponse(r => /\/reporter\/badge$/.test(new URL(r.url()).pathname));
    await page.evaluate(() => { window.dispatchEvent(new Event("focus")); });
    const badge = await (await answer).json() as { waiting: number };
    if (badge.waiting === 1) break;
  }
  await expect(menuButton).toHaveAccessibleName("Feedback: 1 report waits on you");
  await menuButton.click();
  await page.getByRole("menuitem", { name: "My reports: 1 report waits on you" }).click();
  const panel = page.getByRole("region", { name: "Your reports" });
  const fixBox = panel.getByRole("region", { name: "Fix waiting for your check" });
  await expect(fixBox).toContainText("Adjusted local header spacing.");
  await fixBox.getByRole("button", { name: "It's fixed" }).click();
  await expect(fixBox).toHaveCount(0);
  const afterVerify = (await agent<{ report: Report }>("GET", `/api/queues/${qid}/reports/${rid}`)).report;
  expect(afterVerify.state).toBe("verified");

  // 2. Artifact view: FeedbackMenu in top bar, ? KeysSheet row, and F from inside iframe.
  await page.goto(`${d.base}/a/${aid}`);
  await expect(menuButton).toBeVisible();
  await expect(page.frameLocator("iframe.frame").locator("h1")).toHaveText("Local artifact");
  await page.keyboard.press("?");
  const keysDialog = page.getByRole("dialog");
  await expect(keysDialog).toContainText("Report a problem with Clax");
  await page.keyboard.press("Escape");
  await expect(keysDialog).toHaveCount(0);

  // Move pointer over shell then click inside the artifact iframe (frame gesture + focus) and press F: bridge forwards F to open capture.
  await page.mouse.move(5, 5);
  await page.frameLocator("iframe.frame").locator("#go").click();
  await page.keyboard.press("f");
  await expect(bar).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(bar).toHaveCount(0);

  // 3. Visiting via 127.0.0.1 also displays FeedbackMenu and files a report cleanly.
  await page.goto(`${ipOrigin}/`);
  await expect(menuButton).toBeVisible();
  expect((await call(page, "GET", "/_app/feedback/config")).json).toMatchObject({
    enabled: true,
    instance: ipOrigin,
    queue: qid,
  });
  await page.keyboard.press("f");
  await expect(bar).toBeVisible();
  await page.keyboard.press("s");
  await composer.getByRole("textbox", { name: "Report" }).fill("Report from 127.0.0.1.");
  await composer.getByRole("button", { name: "Send" }).click();
  await expect(page.getByRole("status", { name: "Filed" })).toBeVisible();

  const listedAfter = await agent<ReportPage>("GET", `/api/queues/${qid}/reports`);
  expect(listedAfter.reports).toHaveLength(2);

  // Zero outbound requests to clax.dev or any other external host (only localhost, 127.0.0.1, and the local artifact frame origin), zero CSP violations, zero reporter refusals.
  expect([...origins].sort()).toEqual([ipOrigin, `http://${aid}.localhost:${d.port}`, d.base].sort());
  expect(await cspViolations(page)).toEqual([]);
  expect(refused).toEqual([]);
});
