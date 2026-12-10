// A clax's Inspect page (`/inspect/<id>`, the artifact view's more menu)
// on a real daemon: a clax with a finished ClaxBot run on one of its
// threads, driven against a scripted Messages API (fake-messages.ts).
// Inspect opens from the more menu and shows a file's stored contents and
// the run's steps; a reload keeps what is open. With CLAX_INSPECT_SHOTS
// set, it also renders the page at desktop and phone width in light and
// dark into that directory.
import { mkdirSync } from "node:fs";
import { api, contentFrame, expect, postThread, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, finishTurn, scriptTurn } from "./fake-messages";

const SHOTS = process.env.CLAX_INSPECT_SHOTS;

/** A daemon of the test's own, on `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

const FILES = {
  "index.html": "<main><h2>Totals</h2></main>",
  "notes/round.txt": "Round to cents.\n",
};

test("Inspect opens from the more menu and shows a file and a run's steps", async ({ page }) => {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Read the page", "const a = await clax.artifact.get();\nreturn a.title;", "Reading the page first."),
    finishTurn("The totals row now rounds to cents."),
  ]);
  const d = await botDaemon(fake);
  try {
    const { artifact } = await publish(d.base, d.token, "Totals", FILES);
    const id = artifact.id;
    const t = await postThread(d.base, id, "The totals row should round to cents.");
    const { run } = await api(d.base, d.token, "/api/bot/runs", { method: "POST", body: JSON.stringify({ thread_ids: [t.id], artifact_id: id }) }) as { run: { id: string } };
    await expect.poll(async () => ((await api(d.base, d.token, `/api/bot/runs/${run.id}`)) as { run: { status: string } }).run.status).toBe("finished");

    await page.goto(`${d.base}/a/${id}`);
    await contentFrame(page, id, 1);
    await page.getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "Inspect" }).click();
    await expect(page).toHaveURL(`${d.base}/inspect/${id}`);
    await expect(page.getByRole("heading", { name: /Inspect/ })).toContainText("Totals");

    // Files: the tree holds every file; one opens to its stored text.
    const files = page.getByRole("navigation", { name: "Files" });
    await expect(files.getByRole("button", { name: /^index\.html/ })).toBeVisible();
    await files.getByRole("button", { name: /^round\.txt/ }).click();
    await expect(page).toHaveURL(`${d.base}/inspect/${id}?file=notes%2Fround.txt`);
    await expect(page.getByRole("region", { name: "Contents" })).toContainText("Round to cents.");

    // Runs: the thread's run, and its steps.
    await page.getByRole("tab", { name: "Runs" }).click();
    const row = page.locator(`button[data-run="${run.id}"]`);
    await expect(row).toContainText("Thread");
    await expect(row).toContainText("Finished");
    await row.click();
    const steps = page.getByRole("list", { name: "Steps" });
    await expect(steps).toContainText("Reading the page first.");
    const script = steps.locator("li.script details");
    await script.locator("summary").click();
    await expect(script.getByLabel("Calls")).toContainText("artifact.get");
    await expect(script.getByLabel("Code")).toContainText("return a.title;");
    await expect(steps.locator(".finish")).toContainText("Done");

    // A reload keeps the run open.
    await page.reload();
    await expect(page.getByRole("list", { name: "Steps" })).toContainText("Reading the page first.");
    expect(fake.left()).toBe(0);

    if (SHOTS) {
      mkdirSync(SHOTS, { recursive: true });
      for (const [size, viewport] of [["desktop", { width: 1440, height: 900 }], ["phone", { width: 390, height: 844 }]] as const) {
        await page.setViewportSize(viewport);
        for (const theme of ["light", "dark"] as const) {
          await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
          await page.goto(`${d.base}/inspect/${id}?file=notes%2Fround.txt`);
          await expect(page.getByRole("region", { name: "Contents" })).toContainText("Round to cents.");
          await page.screenshot({ path: `${SHOTS}/inspect-files-${theme}-${size}.png`, fullPage: true });
          expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(viewport.width);
          await page.goto(`${d.base}/inspect/${id}?tab=runs&run=${run.id}`);
          await expect(page.getByRole("list", { name: "Steps" })).toContainText("Reading the page first.");
          await page.screenshot({ path: `${SHOTS}/inspect-run-${theme}-${size}.png`, fullPage: true });
          expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(viewport.width);
        }
      }
    }
  } finally {
    await d.stop();
    await fake.stop();
  }
});
