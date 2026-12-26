// A page is handed only the capabilities approved for its version, and the
// owner approves what a version adds from a bar over the page (plan
// 2026-10-26-quickstart-d-permissions, Decisions 9 and 15). The declared host is under `.invalid`, so the
// daemon's fetch after approving never reaches a network (`upstream_error`).
import type { Frame, Page } from "@playwright/test";
import { expect, CONTRACT, api, contentFrame, openArtifact, publishWith, startDaemon, streamLive, test, type Daemon } from "./fixtures";
import { type Person, connect, invite, leave } from "./people-helpers";
import { walkthroughShot } from "./walkthrough";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

// The page reports what it can use at load and again on each change it
// hears (onAvailable), with \`doc\`, a mark this document drew at load (a
// reload draws another), and \`heard\`, every change in order.
const PAGE = `<!doctype html><html><head><title>Forecast</title></head><body><p>forecast</p>
<script>
const doc = Math.random();
const heard = [];
const report = async () => {
  const hasNet = await clax.net.available;
  const hasDb = await clax.db.available;
  window.r = { net: hasNet, db: hasDb, state: await clax.permissions.state("net"), doc, heard: [...heard] };
};
for (const name of ["net", "shell"]) clax[name].onAvailable(a => { heard.push(name + ":" + a); void report(); });
window.fetchHost = async h => !(await clax.net.available) ? "no net" : clax.net.fetch("https://" + h + "/x").then(r => "status:" + r.status, e => e.code);
window.askShell = () => clax.shell.can("comment").then(() => "ok", e => e.code);
void report();
</script></body></html>`;

type R = { net: boolean; db: boolean; state: string; doc: number; heard: string[] };
/** What the page in `page`'s frame for version `n` reports, once it has run; null while it loads or reloads. */
async function reported(page: Page, id: string, n: number): Promise<R | null> {
  const f = page.frame({ url: new RegExp(`${id}\\.localhost:\\d+/_clax/v/${n}/`) });
  if (!f) return null;
  return f.evaluate(() => (window as unknown as { r?: R }).r ?? null).catch(() => null);
}
const fetchHost = (f: Frame, host: string) => f.evaluate(h => (window as unknown as { fetchHost(h: string): Promise<string> }).fetchHost(h), host);
const barText = (page: Page) => page.locator("[data-approval-bar] span");

test("an unapproved capability resolves null and appears once the owner approves", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Forecast", PAGE, { net: { hosts: ["api.clax.invalid"] }, db: {} }, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await expect.poll(() => reported(page, artifact.id, 1)).toMatchObject({ net: false, db: true, state: "unavailable" });
  await expect(barText(page)).toHaveText("v1 asks for: the internet (api.clax.invalid)");
  await page.getByRole("button", { name: "Review" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Let “Forecast” use these?");
  await dialog.getByRole("button", { name: "Approve", exact: true }).click();
  // The open page hears the approval: no reload.
  await expect.poll(() => reported(page, artifact.id, 1)).toMatchObject({ net: true, db: true, heard: ["net:true"] });
  await expect(page.locator("[data-approval-bar]")).toHaveCount(0);
  const f = await contentFrame(page, artifact.id, 1);
  expect(await fetchHost(f, "api.clax.invalid")).toBe("upstream_error");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("a version that adds a host asks again and the approved host keeps working", async ({ page }) => {
  const caps1 = { net: { hosts: ["api.clax.invalid"] }, db: {} };
  const { artifact } = await publishWith(d.base, d.token, "Forecast hosts", PAGE, caps1, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await barText(page).waitFor();
  await page.getByRole("button", { name: "Review" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Approve", exact: true }).click();
  await expect.poll(() => reported(page, artifact.id, 1)).toMatchObject({ net: true });

  await api(d.base, d.token, `/api/artifacts/${artifact.id}/versions`, {
    method: "POST",
    body: JSON.stringify({ if_version: 1, capabilities: { ...caps1, net: { hosts: ["api.clax.invalid", "api2.clax.invalid"] } }, files: { "index.html": { content: PAGE, encoding: "utf8" } } }),
  });
  await openArtifact(page, d.base, artifact.id, 2);
  await expect(barText(page)).toHaveText("v2 asks for: the internet (api2.clax.invalid)");
  await expect.poll(() => reported(page, artifact.id, 2)).toMatchObject({ net: true });
  const f = await contentFrame(page, artifact.id, 2);
  expect(await fetchHost(f, "api.clax.invalid")).toBe("upstream_error");
  expect(await fetchHost(f, "api2.clax.invalid")).toBe("not_declared");
});

test("approving and withdrawing reach the open page as onAvailable, with no reload", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Forecast live", PAGE, { net: { hosts: ["api.clax.invalid"] }, shell: {} }, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await expect.poll(() => reported(page, artifact.id, 1)).toMatchObject({ net: false, heard: [] });
  const { doc } = (await reported(page, artifact.id, 1))!;
  const f = await contentFrame(page, artifact.id, 1);
  expect(await f.evaluate(() => (window as unknown as { askShell(): Promise<string> }).askShell())).toBe("not_granted");

  await page.getByRole("button", { name: "Review" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Approve", exact: true }).click();
  await expect.poll(async () => (await reported(page, artifact.id, 1))?.heard.slice().sort()).toEqual(["net:true", "shell:true"]);
  await expect(page.locator("[data-approval-bar]")).toHaveCount(0);
  // The same document: the frame was not reloaded, and \`available\` read now is true.
  expect(await reported(page, artifact.id, 1)).toMatchObject({ net: true, doc });
  expect(await f.evaluate(() => (window as unknown as { clax: { shell: { available: Promise<boolean> } } }).clax.shell.available)).toBe(true);
  expect(await fetchHost(f, "api.clax.invalid")).toBe("upstream_error");

  // Withdrawing the approval of shell, in the Permissions panel.
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  const panel = page.getByRole("dialog", { name: /Permissions for/ });
  await panel.locator("[data-permission='approved:shell']").getByRole("button", { name: "Revoke" }).click();
  await expect(panel.locator("[data-permission='approved:shell']")).toHaveCount(0);
  await expect.poll(async () => (await reported(page, artifact.id, 1))?.heard.at(-1)).toBe("shell:false");
  expect(await f.evaluate(() => (window as unknown as { askShell(): Promise<string> }).askShell())).toBe("not_granted");
  expect(await reported(page, artifact.id, 1)).toMatchObject({ net: true, doc });
  await expect(panel).toBeVisible();
});

test("only the owner sees the bar", async ({ browser }) => {
  const lan = await startDaemon({ bind: "0.0.0.0" });
  const ownerCtx = await browser.newContext();
  let sam: Person | undefined;
  try {
    const inv = await invite(lan, "Sam");
    test.skip("skip" in inv, "skip" in inv ? inv.skip : "");
    sam = await connect(browser, (inv as { command: string }).command, "Sam");
    const { artifact } = await publishWith(lan.base, lan.token, "Forecast owner", PAGE, { net: { hosts: ["api.clax.invalid"] } }, CONTRACT);
    // The owner sees the bar: the control.
    const owner = await ownerCtx.newPage();
    await owner.goto(`${lan.base}/a/${artifact.id}`);
    await expect(barText(owner)).toHaveText("v1 asks for: the internet (api.clax.invalid)");
    // Sam's view has loaded the artifact. The daemon withholds the approval
    // from a connected person, and the view takes the answer again once its
    // stream is live (the step that gives the owner's view its bar), so the
    // absence is judged after both.
    await sam.page.goto(`${sam.lan}/a/${artifact.id}`);
    await expect(sam.page.locator(".topbar")).toContainText("Forecast owner");
    await streamLive(sam.page);
    const seen = await sam.page.evaluate(async id => (await (await fetch(`/api/artifacts/${id}`)).json()).artifact as { may_approve?: boolean; pending_capabilities?: unknown }, artifact.id);
    expect(seen.may_approve ?? false).toBe(false);
    expect(seen.pending_capabilities ?? null).toBeNull();
    await expect(sam.page.locator("[data-approval-bar]")).toHaveCount(0);
  } finally {
    await leave(sam);
    await ownerCtx.close();
    await lan.stop();
  }
});

test("the Permissions panel revokes the internet and the page asks again", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Forecast panel", PAGE, { net: { hosts: ["api.clax.invalid"] } }, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await barText(page).waitFor();
  await page.getByRole("button", { name: "Review" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Approve", exact: true }).click();
  await expect.poll(() => reported(page, artifact.id, 1)).toMatchObject({ net: true });
  const f = await contentFrame(page, artifact.id, 1);

  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  const panel = page.getByRole("dialog", { name: /Permissions for/ });
  const row = panel.locator("[data-permission=net]");
  await expect(row).toContainText("The internet (api.clax.invalid)");
  await expect(row).toContainText("Allowed since");
  await row.getByRole("button", { name: "Revoke" }).click();
  await expect(row).toContainText("Asks on first use");
  await expect(row.getByRole("button", { name: "Revoke" })).toHaveCount(0);
  await panel.getByRole("button", { name: "Close" }).click();

  // The page asks again, in the existing dialog.
  const answer = fetchHost(f, "api.clax.invalid");
  const ask = page.getByRole("dialog", { name: "Let “Forecast panel” use the internet?" });
  await expect(ask).toBeVisible();
  await ask.getByRole("button", { name: "Don't allow", exact: true }).click();
  expect(await answer).toBe("not_granted");
});

test("a clax waiting to be framed is named by its title in the bar and the panel, and the framed clax's panel says who may show it", async ({ page }) => {
  const shown = await publishWith(d.base, d.token, "Budget", PAGE, { frame: { share: "*" } }, CONTRACT);
  const B = shown.artifact.id;
  const { artifact } = await publishWith(d.base, d.token, "Forecast frames", PAGE, { frame: { sites: [B] } }, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await expect(barText(page)).toHaveText(`v1 asks for: other claxen (“Budget” (${B}))`);
  await walkthroughShot(page, "approval-bar", { clip: page.locator("[data-approval-bar]") });
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  const panel = page.getByRole("dialog", { name: /Permissions for/ });
  const row = panel.locator("[data-permission='pending:frame']");
  await expect(row).toContainText(`Other claxen (“Budget” (${B}))`);
  await expect(row).toContainText("Waiting for approval");
  await expect(panel.locator("[data-testid=frame-share]")).toHaveCount(0);
  await panel.getByRole("button", { name: "Close" }).click();

  await openArtifact(page, d.base, B, 1);
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  await expect(page.getByRole("dialog", { name: /Permissions for/ }).locator("[data-testid=frame-share]"))
    .toHaveText("This clax's declaration lets any website show it inside its pages, even while you are signed in to it.");
  await walkthroughShot(page, "permissions-share", { clip: page.getByRole("dialog", { name: /Permissions for/ }) });
});

test("a clax waiting to be framed is approved in the Permissions panel and listed there as approved, by its title and ID", async ({ page }) => {
  const B = (await publishWith(d.base, d.token, "Ledger", PAGE, { frame: { share: "*" } }, CONTRACT)).artifact.id;
  const { artifact } = await publishWith(d.base, d.token, "Forecast frames it", PAGE, { frame: { sites: [B] } }, CONTRACT);
  await openArtifact(page, d.base, artifact.id, 1);
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  const panel = page.getByRole("dialog", { name: /Permissions for/ });
  await panel.locator("[data-permission='pending:frame']").getByRole("button", { name: "Review" }).click();
  const dialog = page.getByRole("dialog", { name: "Let “Forecast frames it” use these?" });
  await expect(dialog).toContainText(`“Ledger” (${B})`);
  await walkthroughShot(page, "approval-dialog", { clip: dialog, pad: 2 });
  // A frame site approved reloads the page, which closes the panel; that
  // load is waited for, so that it does not interrupt the navigation below.
  await page.waitForLoadState("load");
  const reloaded = page.waitForEvent("load");
  await dialog.getByRole("button", { name: "Approve", exact: true }).click();
  await reloaded;
  // The server holds it: nothing waits; opened again, the panel lists the clax approved.
  await expect.poll(async () => ((await api(d.base, d.token, `/api/artifacts/${artifact.id}`)) as { artifact: { pending_capabilities?: unknown } }).artifact.pending_capabilities ?? null).toBeNull();
  await page.goto("about:blank");
  await openArtifact(page, d.base, artifact.id, 1);
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Permissions…" }).click();
  const approved = page.getByRole("dialog", { name: /Permissions for/ }).locator("[data-permission='approved:frame']");
  await expect(approved).toContainText(`Other claxen (“Ledger” (${B}))`);
  await expect(approved).toContainText("Approved for v1");
  await expect(page.getByRole("dialog", { name: /Permissions for/ }).locator("[data-permission='pending:frame']")).toHaveCount(0);
  await walkthroughShot(page, "permissions-approved", { clip: page.getByRole("dialog", { name: /Permissions for/ }) });
});
