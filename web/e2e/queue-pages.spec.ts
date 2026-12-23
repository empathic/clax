// A queue's own page and a report's own page (the DevTools panel BRIEF's
// Addendum 2), on a real daemon: the owner opens /queues/<qid> from the
// Queues index, sees a report filed by a deployer's reporter (minted and
// filed with the SDK's own clients, as a site's backend and page do), opens
// /queues/<qid>/<tid>, replies and resolves there; a second report filed
// meanwhile appears on the queue's page with no reload, said in its status
// line. /reports lists reports too, and a click on a row opens the report.
import { ReporterClient } from "../sdk/src/reporter";
import { ServiceClient } from "../sdk/src/service";
import { expect, startDaemon, test } from "./fixtures";

const SITE = "https://app.example.com";

test("a queue and each of its reports are pages of their own, live", async ({ browser }) => {
  test.slow();
  const d = await startDaemon();
  try {
    const owner = await browser.newPage();
    await owner.goto(`${d.base}/queues`);
    const made = await owner.evaluate(async site => {
      const post = (p: string, b: unknown) => fetch(p, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b) }).then(r => r.json());
      const q = await post("/api/queues", { name: "Changeling feedback", origins: [site], reporters_see: "own" });
      const g = await post(`/api/queues/${q.queue.id}/service-grants`, { name: "backend" });
      return { qid: q.queue.id as string, token: g.token as string, key: g.private_key as string };
    }, SITE);
    const service = new ServiceClient({ instance: d.base, queue: made.qid, token: made.token, privateKey: made.key });
    // The reporter's page is on the site: its requests carry the site's origin.
    const reporter = new ReporterClient({
      instance: d.base, queue: made.qid,
      auth: publicKey => service.mintReporterToken({ reporter_id: "u1", origin: SITE, public_key: publicKey }),
      fetch: (u, init) => fetch(u, { ...init, headers: { ...(init?.headers as Record<string, string>), origin: SITE } }),
    });
    const file = (body: string) => reporter.fileReport({ url: `${SITE}/invoices/1`, title: "Invoice 1", anchor: { kind: "artifact", selector: null, quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "" }, body });
    const first = await file("The total is wrong");

    // The index links each queue to its own page.
    await owner.reload();
    await owner.getByRole("link", { name: "Changeling feedback", exact: true }).click();
    await owner.waitForURL(`${d.base}/queues/${made.qid}`);
    await expect(owner).toHaveTitle("Changeling feedback · Queues · Clax");
    await expect(owner.getByRole("heading", { name: "Changeling feedback" })).toBeVisible();
    const card = owner.getByRole("link", { name: /^The total is wrong/ });
    await expect(card).toHaveAttribute("href", `/queues/${made.qid}/${first.id}`);

    // Live: a report filed now appears in place, and is said.
    await file("The date is wrong too");
    await expect(owner.getByRole("link", { name: /^The date is wrong too/ })).toBeVisible();
    await expect(owner.locator(".qview > [aria-live]")).toHaveText("1 new report.");

    // The report's own page: its thread, reply and resolve.
    await card.click();
    await owner.waitForURL(`${d.base}/queues/${made.qid}/${first.id}`);
    await expect(owner.getByRole("heading", { name: "The total is wrong" })).toBeVisible();
    await expect(owner).toHaveTitle("The total is wrong · Changeling feedback · Clax");
    const talk = owner.getByRole("region", { name: "Conversation" });
    await talk.getByRole("textbox", { name: "Reply" }).fill("Fixed in the next build");
    await talk.getByRole("button", { name: "Reply", exact: true }).click();
    await expect(talk.getByRole("status")).toHaveText("Replied.");
    await expect(talk.getByText("Fixed in the next build")).toBeVisible();
    // Resolve asks why first.
    const actions = owner.getByRole("region", { name: "Actions" });
    await actions.getByRole("button", { name: "Resolve", exact: true }).click();
    await actions.getByRole("combobox", { name: "Reason" }).selectOption("fixed");
    await actions.locator("form").getByRole("button", { name: "Resolve", exact: true }).click();
    await expect(actions.getByRole("status")).toHaveText("Resolved: fixed.");
    await expect(owner.locator(".rview .state")).toHaveText("Resolved");
    // The reporter reads the reply.
    const mine = await reporter.myReports();
    expect(mine.reports.find(r => r.id === first.id)?.comments.map(c => c.body)).toContain("Fixed in the next build");
    await owner.locator(".rview .back").getByRole("link", { name: "Changeling feedback" }).click();
    await owner.waitForURL(`${d.base}/queues/${made.qid}`);
  } finally {
    await d.stop();
  }
});

test("/reports lists a report, and a click on its row opens the report", async ({ browser }) => {
  test.slow();
  const d = await startDaemon();
  try {
    const owner = await browser.newPage();
    await owner.goto(`${d.base}/queues`);
    const made = await owner.evaluate(async site => {
      const post = (p: string, b: unknown) => fetch(p, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(b) }).then(r => r.json());
      const q = await post("/api/queues", { name: "Changeling feedback", origins: [site], reporters_see: "own" });
      const g = await post(`/api/queues/${q.queue.id}/service-grants`, { name: "backend" });
      return { qid: q.queue.id as string, token: g.token as string, key: g.private_key as string };
    }, SITE);
    const service = new ServiceClient({ instance: d.base, queue: made.qid, token: made.token, privateKey: made.key });
    const reporter = new ReporterClient({
      instance: d.base, queue: made.qid,
      auth: publicKey => service.mintReporterToken({ reporter_id: "u1", origin: SITE, public_key: publicKey }),
      fetch: (u, init) => fetch(u, { ...init, headers: { ...(init?.headers as Record<string, string>), origin: SITE } }),
    });
    const first = await reporter.fileReport({ url: `${SITE}/invoices/1`, title: "Invoice 1", anchor: { kind: "artifact", selector: null, quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "" }, body: "The total is wrong" });

    await owner.goto(`${d.base}/reports`);
    const row = owner.locator(`.rrow[data-id="${first.id}"]`).getByRole("link");
    await expect(row).toBeVisible();
    await expect(owner.locator(".gskel")).toHaveCount(0);
    await expect(owner.locator("main[aria-busy=true]")).toHaveCount(0);
    await row.click();
    await owner.waitForURL(`${d.base}/queues/${made.qid}/${first.id}`);
    await expect(owner.getByRole("heading", { name: "The total is wrong" })).toBeVisible();
  } finally {
    await d.stop();
  }
});
