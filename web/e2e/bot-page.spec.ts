// The `bot` capability on a real daemon (docs/contract.md "The `bot`
// capability"): a clax's page, open in the owner's Clax, serves its pack's
// page operation `board.selection` and starts the pack's agent, whose
// script asks the page for the selection and finishes with it. Nothing is
// stubbed: the daemon drives the run against a scripted Messages API
// (fake-messages.ts), and every wait is on what the page shows.
import { api, approve, contentFrame, expect, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, scriptTurn } from "./fake-messages";

/** A daemon of the test's own, on `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

/** A board pack whose one operation the page answers, with one agent. */
const FILES: Record<string, string> = {
  "clax.json": JSON.stringify({ capabilities: { bot: {} }, bot: { packs: ["board"] } }),
  "packs/board/pack.json": JSON.stringify({ clax_pack: "1.0", page: ["selection"] }),
  "packs/board/surface.d.ts": [
    "/** A board for tests. */",
    "declare const board: {",
    "  /** The IDs of the cards the viewer has selected now. @read */",
    "  selection(): Promise<string[]>;",
    "};",
    "interface Kinds {",
    "  /** Picks the selected cards. @allow board.* */",
    "  task(request: Task): Outcome;",
    "}",
    "interface Task { ask: string }",
    "interface Outcome { summary: string; picked: string[] }",
    "",
  ].join("\n"),
  "packs/board/agents/picker.json": JSON.stringify({ kind: "task", allow: ["board.selection"], model: "quick", words: "You pick the selected cards." }),
  "index.html": `<!doctype html><html><head><title>Board</title></head><body>
<ul><li class="selected" data-id="c1">Spec</li><li data-id="c2">Tests</li></ul>
<button id="pick">Pick</button> <output id="out">loading</output>
<script type="module">
const out = document.getElementById("out");
const bot = await claude.use("bot");
if (!bot) { out.textContent = "no bot"; } else {
  await bot.serve({ "board.selection": () => [...document.querySelectorAll(".selected")].map(e => e.dataset.id) });
  out.textContent = "ready";
  document.getElementById("pick").onclick = async () => {
    const run = await bot.start("board/picker", { ask: "Pick" });
    run.on("step", e => { out.textContent = "step " + e.step; });
    try { out.textContent = "picked " + (await run.done).picked.join(","); }
    catch (e) { out.textContent = "ended " + e.code; }
  };
}
</script></body></html>`,
};

test("a page starts its clax's agent and answers its selection", async ({ page }) => {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Read the selection", "return await clax.board.selection();"),
    { blocks: [{ type: "tool_use", id: "tu_finish", name: "finish", input: { summary: "Picked the spec.", picked: ["c1"] } }], stop: "tool_use" },
  ]);
  const d = await botDaemon(fake);
  try {
    const { artifact } = await publish(d.base, d.token, "Board", FILES);
    const { packs } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/pack-approvals`) as { packs: { hash: string }[] };
    await api(d.base, d.token, `/api/artifacts/${artifact.id}/pack-approvals/board`, { method: "PUT", body: JSON.stringify({ version: 1, hash: packs[0].hash }) });
    await approve(d.base, d.token, artifact.id);
    await page.goto(`${d.base}/a/${artifact.id}`);
    const frame = await contentFrame(page, artifact.id, 1);
    const out = frame.locator("#out");
    await expect(out).toHaveText("ready");
    await frame.locator("#pick").click();
    await expect(out).toHaveText("picked c1");
    // The run's script was answered the page's selection.
    expect(JSON.stringify(fake.requests.at(-1))).toContain("c1");
    expect(fake.left()).toBe(0);
  } finally {
    await d.stop();
    await fake.stop();
  }
});
