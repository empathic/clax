// A ClaxBot run's steps showing what a clax's pack's library did under a
// script's call (RunSteps, LibraryCalls), on a real daemon driven against a
// scripted Messages API (fake-messages.ts). The clax's second version brings
// the pack `tally`, whose case passes before the version publishes; a thread
// run then binds it and its script calls `clax.tally.bump`. Inspect's run
// opens the script's card, and the call's row opens to the library's inner
// calls, its console line and the compute charged. With
// CLAX_WALKTHROUGH_SHOTS set (walkthrough.ts), it photographs that card.
import { api, expect, postThread, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, finishTurn, scriptTurn } from "./fake-messages";
import { WALKTHROUGH_DIR, walkthroughShot } from "./walkthrough";

/** A daemon of the test's own, on `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

/** The pack `tally`: one write operation and the case that holds it. */
const TALLY: Record<string, string> = {
  "clax.json": JSON.stringify({ contract: "clax@1.0", capabilities: { db: {} }, packs: ["tally"] }),
  "packs/tally/pack.json": JSON.stringify({ clax_pack: "1.0", needs: { db: { read: ["counts"], write: ["counts"] } }, data: 1 }),
  "packs/tally/surface.d.ts": [
    "/** A tally of counts by name. */",
    "declare const tally: {",
    "  /** Adds one to the count `id`, and answers it. @write @throws conflict */",
    "  bump(id: string): Promise<number>;",
    "};",
    "",
  ].join("\n"),
  "packs/tally/lib.js": [
    "export async function bump(id) {",
    "  const doc = await clax.db.get(\"counts\", id);",
    "  const n = (doc === null ? 0 : doc.data.n) + 1;",
    "  const write = doc === null",
    "    ? { op: \"set\", collection: \"counts\", id, data: { n } }",
    "    : { op: \"update\", collection: \"counts\", id, data: { n }, if_version: doc.version };",
    "  await clax.db.batch([write]);",
    "  console.log(`count ${id} is ${n}`);",
    "  return n;",
    "}",
    "",
  ].join("\n"),
  "packs/tally/cases/bump-new.json": JSON.stringify({ test: "tally.bump", args: ["a"], expect: { result: 1, documents: { counts: { a: { n: 1 } } } } }),
};

test("a run's steps show what a pack's library did under its call", async ({ page }) => {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Bump the tally", "return await clax.tally.bump(\"visits\");", "Counting the visit through the clax's tally."),
    finishTurn("The visits count is 1."),
  ]);
  const d = await botDaemon(fake);
  try {
    const page1 = "<main><h2>Tally</h2></main>";
    const { artifact } = await publish(d.base, d.token, "Tally", { "index.html": page1 });
    const id = artifact.id;
    // Version 2 brings the pack: its case runs and passes before it publishes.
    await publish(d.base, d.token, "Tally", { "index.html": page1, ...TALLY }, 1, id);
    const t = await postThread(d.base, id, "Count a visit.");
    const { run } = await api(d.base, d.token, "/api/bot/runs", { method: "POST", body: JSON.stringify({ thread_ids: [t.id], artifact_id: id }) }) as { run: { id: string } };
    await expect.poll(async () => ((await api(d.base, d.token, `/api/bot/runs/${run.id}`)) as { status: string }).status).toBe("finished");

    await page.goto(`${d.base}/inspect/${id}?tab=runs&run=${run.id}`);
    const steps = page.getByRole("list", { name: "Steps" });
    await expect(steps).toContainText("Counting the visit through the clax's tally.");
    const script = steps.locator("li.script details").first();
    await script.locator(":scope > summary").click();
    const calls = script.getByLabel("Calls", { exact: true });
    await expect(calls).toContainText("tally.bump");
    // The call's library: two inner calls and one log line, opened.
    const library = calls.locator("details.lib");
    await expect(library.locator(":scope > summary")).toHaveText("2 inner calls, 1 log line");
    await library.locator(":scope > summary").click();
    const inner = library.getByLabel("Inner calls", { exact: true });
    await expect(inner).toContainText("db.get");
    await expect(inner).toContainText("counts/visits");
    await expect(inner).toContainText("db.batch");
    await expect(inner).toContainText("1 write: 1 set");
    await expect(library.getByLabel("Library logs", { exact: true })).toHaveText("count visits is 1");
    await expect(library).toContainText("charged (library.compute.tally)");
    expect(fake.left()).toBe(0);

    if (WALKTHROUGH_DIR) {
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
      await walkthroughShot(page, "run-library-calls", { clip: script, pad: 16 });
    }
  } finally {
    await d.stop();
    await fake.stop();
  }
});
