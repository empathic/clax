// ClaxBot on a real daemon (docs/superpowers/specs/2026-10-21-claxbot-design.md
// §10, §11): no route is stubbed. The daemon drives runs against a scripted
// Messages API (fake-messages.ts) whose address `[bot] base_url` names, its
// instance key in `[bot] api_key_env`'s variable. A thread sent to ClaxBot
// from the Send menu runs on the daemon and its run panel follows the run's
// events to its end; the admin pages read and change the daemon's people,
// provider and pricing; the audit view lists the run's events. A run a
// connected person starts publishes and replies as ClaxBot for them
// (docs/contract.md "Attribution"), never as the owner.
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { api, expect, openArtifact, postThread, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, finishTurn, scriptTurn } from "./fake-messages";
import { showThreads } from "./threads-helpers";
import { threadIn } from "./hosted-helpers";
import { type Person, connect, invite, leave } from "./people-helpers";
import { WALKTHROUGH_DIR, walkthroughShot } from "./walkthrough";

/** A daemon of the test's own, on `fake`. */
const botDaemon = (fake: { base: string }) => startDaemon({
  config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
  env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
});

test("a person out of credits buys more from the banner, and ClaxBot runs for them again", async ({ page }) => {
  const fake = await fakeMessages([finishTurn("Rounded to cents.")]);
  // The in-process provider: its page is the return address, paid at once.
  const d = await startDaemon({
    config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\nfree_weekly_credits = 0\n[bot.payments]\nprovider = "fake"\n`,
    env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
  });
  try {
    const { artifact } = await publish(d.base, d.token, "Buy credits", { "index.html": "<main><h2>Totals</h2></main>" });
    const t = await postThread(d.base, artifact.id, "The totals row should round to cents.");
    const openCard = async () => {
      await openArtifact(page, d.base, artifact.id, 1);
      if (!(await page.locator("aside.sidebar").isVisible())) await page.getByRole("button", { name: /Threads/ }).first().click();
      const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
      await card.getByRole("button", { name: "Choose the agent" }).click();
      return card;
    };
    // The gallery's banner says why ClaxBot cannot run, and links to buying.
    await page.goto(d.base);
    await page.getByRole("alert").filter({ hasText: "This Clax gives no weekly credits." }).getByRole("link", { name: "Buy credits" }).click();
    await page.getByRole("button", { name: "Continue to payment, $10.00" }).click();

    // Back on Buy ClaxBot credits: confirmed, with the balance.
    await expect(page.getByRole("status").filter({ hasText: "Payment complete. 1,000 credits were added. You now have 1,000 bought credits." })).toBeVisible();
    await expect(page).toHaveURL(`${d.base}/settings/buy`);

    // ClaxBot runs for them, out of what they bought.
    const card = await openCard();
    const bot = card.getByRole("group", { name: "Clax" }).getByRole("menuitemradio", { name: /ClaxBot/ });
    await bot.click();
    await card.getByRole("button", { name: "Send to ClaxBot" }).click();
    await expect(page.getByRole("complementary", { name: "ClaxBot" }).locator(".st")).toHaveText("Finished");
    const me = await (await fetch(`${d.base}/api/me/bot`, { headers: { authorization: `Bearer ${d.token}` } })).json() as { week: { purchased_milli: number } };
    expect(me.week.purchased_milli).toBeLessThan(1_000_000);
    await page.goto(d.base);
    // With credits bought, a week that gives none shows no banner.
    await expect(page.getByText("This Clax gives no weekly credits.")).toHaveCount(0);
  } finally {
    await d.stop();
    await fake.stop();
  }
});

test("a Send to ClaxBot runs on the daemon and the run panel follows it to its end", async ({ page }) => {
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Read the page", "const a = await clax.artifact.get();\nreturn a.title;", "Reading the page first."),
    finishTurn("The totals row now rounds to cents."),
  ]);
  const d = await botDaemon(fake);
  try {
    const { artifact } = await publish(d.base, d.token, "Send to ClaxBot", { "index.html": "<main><h2>Totals</h2></main>" });
    const t = await postThread(d.base, artifact.id, "The totals row should round to cents.");
    await openArtifact(page, d.base, artifact.id, 1);
    await showThreads(page);
    const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
    await card.getByRole("button", { name: "Choose who it goes to" }).click();
    const bot = card.getByRole("group", { name: "Clax" }).getByRole("menuitemradio", { name: /ClaxBot/ });
    await expect(bot).toContainText("Runs in Clax · instance key");
    await bot.click();
    await card.getByRole("button", { name: "Send to ClaxBot" }).click();
    const panel = page.getByRole("complementary", { name: "ClaxBot" });
    await expect(panel).toBeVisible();
    await expect(panel.locator(".st")).toHaveText("Finished");
    await expect(panel.locator(".what")).toContainText("Answering one thread · claude-sonnet-5-5");
    await expect(panel).toContainText("Reading the page first.");
    const script = panel.locator("li.script details");
    await expect(script.locator("summary")).toContainText("1 call");
    await script.locator("summary").click();
    await expect(script.getByLabel("Calls")).toContainText("artifact.get");
    await expect(panel.locator(".finish")).toContainText("The totals row now rounds to cents.");
    await expect(panel.locator(".cost")).toContainText("This run:");
    expect(fake.left()).toBe(0);
    // The finish's summary is ClaxBot's reply on the thread it answered.
    await expect(card).toContainText("The totals row now rounds to cents.");
    await expect(card).toContainText("ClaxBot");

    // The audit view lists the run's events, ClaxBot acting for the owner.
    await page.goto(`${d.base}/settings/audit?group=bot`);
    await expect(page.getByRole("button", { name: /ClaxBot for / }).first()).toBeVisible();
  } finally {
    await d.stop();
    await fake.stop();
  }
});

test("while ClaxBot works on a thread, its card, the drawer's working strip and the top bar agree", async ({ page }) => {
  // No turn yet: the run's first request waits, so ClaxBot stays working until the test pushes one.
  const fake = await fakeMessages([], { hold: true });
  const d = await botDaemon(fake);
  try {
    const { artifact } = await publish(d.base, d.token, "ClaxBot working", { "index.html": "<main><h2>Totals</h2></main>" });
    const t = await postThread(d.base, artifact.id, "The totals row should round to cents.");
    await openArtifact(page, d.base, artifact.id, 1);
    await showThreads(page);
    const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
    await card.getByRole("button", { name: "Choose who it goes to" }).click();
    await card.getByRole("group", { name: "Clax" }).getByRole("menuitemradio", { name: /ClaxBot/ }).click();
    await card.getByRole("button", { name: "Send to ClaxBot" }).click();
    await expect.poll(() => fake.parked()).toBe(1);
    // The top bar's working token, the drawer's working strip and the card all name ClaxBot at work.
    await expect(page.locator(".topbar button.who-work")).toHaveAccessibleName(/ClaxBot/);
    await expect(page.locator(".sidebar .strip.ag")).toContainText("ClaxBot is working on");
    await expect(card.locator(".st.ag")).toContainText("ClaxBot is working on it");
    // The thread is ClaxBot's, as a thread an agent takes is that agent's:
    // the card offers no Send, says no "no agent" nor "not sent", and a
    // reply goes to ClaxBot.
    await expect(card.getByRole("button", { name: /^Send/ })).toHaveCount(0);
    await expect(card).not.toContainText("no agent");
    await expect(card).not.toContainText("not sent");
    await card.getByLabel("Reply").fill("Cents, please");
    await expect(card.locator(".route")).toHaveText("To @ClaxBot");
    if (WALKTHROUGH_DIR) {
      // The run panel lies over the drawer: hidden for the card's capture only.
      const runPanel = await page.getByRole("complementary", { name: "ClaxBot" }).elementHandle();
      await runPanel?.evaluate(el => { (el as HTMLElement).style.visibility = "hidden"; });
      await walkthroughShot(page, "card-working", { clip: card });
      await runPanel?.evaluate(el => { (el as HTMLElement).style.visibility = ""; });
    }
    await walkthroughShot(page, "topbar-working", { clip: page.locator(".topbar") });
    await card.getByLabel("Reply").fill("");
    fake.push(finishTurn("The totals row now rounds to cents."));
    await expect(page.getByRole("complementary", { name: "ClaxBot" }).locator(".st")).toHaveText("Finished");
    await expect(card).toContainText("The totals row now rounds to cents.");
    // Its reply is signed by its participant, as an agent's is.
    await expect(card.locator(".msg.agent .by .author").last()).toContainText("@ClaxBot");
    if (WALKTHROUGH_DIR) {
      await page.getByRole("complementary", { name: "ClaxBot" }).getByRole("button", { name: "Close" }).click();
      await walkthroughShot(page, "card-replied", { clip: card });
    }
  } finally {
    await d.stop();
    await fake.stop();
  }
});

test("the admin pages read and change the daemon's people, provider and pricing", async ({ page }) => {
  const fake = await fakeMessages();
  const d = await botDaemon(fake);
  try {
    // The page that was `/admin` goes to its screen in Settings.
    await page.goto(`${d.base}/admin`);
    await page.waitForURL(`${d.base}/settings/roles`);
    await expect(page.getByRole("heading", { name: "Roles & ClaxBot access", level: 2 })).toBeFocused();
    // The owner, on by default; turning the limit off for them is recorded.
    const unenforced = page.getByRole("switch", { name: /^Unenforced limit for / }).first();
    await expect(unenforced).toHaveAttribute("aria-checked", "false");
    await unenforced.click();
    await expect(unenforced).toHaveAttribute("aria-checked", "true");
    const people = await (await fetch(`${d.base}/api/admin/people`, { headers: { authorization: `Bearer ${d.token}` } })).json() as { person: string; flags: { claxbot_unenforced: boolean } }[];
    expect(people[0]).toMatchObject({ person: "*owner", flags: { claxbot_unenforced: true } });

    // The provider: its URL from config.toml (read-only), its key from the
    // environment, its models from the provider's list.
    await page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: "Model provider" }).click();
    await expect(page.locator("#pv-base")).toHaveValue(fake.base);
    await expect(page.locator("#pv-base")).toHaveAttribute("readonly", "");
    await page.getByRole("button", { name: "Test connection" }).click();
    await expect(page.getByRole("status").filter({ hasText: "Connected" })).toContainText("Connected in");

    // Pricing lists the seeded cost lines.
    await page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: "Pricing" }).click();
    await expect(page.getByRole("spinbutton", { name: /^Margin on / }).first()).toBeVisible();
  } finally {
    await d.stop();
    await fake.stop();
  }
});

test("an admin turns web on and a run searches, fetches a fixture page and lists its sources", async ({ page }) => {
  const dir = await mkdtemp(join(tmpdir(), "clax-web-fixtures-"));
  const fixtures = join(dir, "web.json");
  const PAGE = "https://docs.example.com/runes";
  await writeFile(fixtures, JSON.stringify({
    searches: { "svelte runes": [{ url: PAGE, title: "Runes", description: "State in Svelte 5" }] },
    pages: { [PAGE]: { status: 200, content_type: "text/markdown", text: "# Runes\n\n$state makes a value reactive.\n", links: [] } },
  }));
  const fake = await fakeMessages([
    scriptTurn("tu_1", "Look up runes", "const s = await clax.web.search('svelte runes');\nconst p = await clax.web.fetch(s.results[0].url);\nreturn p.text.length;", "Searching for it."),
    finishTurn("Added what runes are."),
  ]);
  const d = await startDaemon({
    config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
    env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000", CLAX_TEST_WEB_FIXTURES: fixtures },
  });
  try {
    // The admin turns search and fetch on.
    await page.goto(`${d.base}/settings/web`);
    const search = page.getByRole("switch", { name: "Web search" });
    const fetchSw = page.getByRole("switch", { name: "Web fetch" });
    await expect(search).toHaveAttribute("aria-checked", "false");
    await search.click();
    await fetchSw.click();
    await page.getByRole("button", { name: "Save" }).click();
    await expect(page.getByRole("status").filter({ hasText: "Saved." })).toBeVisible();

    // A thread sent to ClaxBot runs a script that searches and fetches.
    const { artifact } = await publish(d.base, d.token, "Web run", { "index.html": "<main><h2>Runes</h2></main>" });
    const t = await postThread(d.base, artifact.id, "Add a line on what runes are.");
    await openArtifact(page, d.base, artifact.id, 1);
    await showThreads(page);
    const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
    await card.getByRole("button", { name: "Choose who it goes to" }).click();
    await card.getByRole("group", { name: "Clax" }).getByRole("menuitemradio", { name: /ClaxBot/ }).click();
    await card.getByRole("button", { name: "Send to ClaxBot" }).click();
    const panel = page.getByRole("complementary", { name: "ClaxBot" });
    await expect(panel.locator(".st")).toHaveText("Finished");
    const script = panel.locator("li.script details");
    await expect(script.locator("summary")).toContainText("2 calls");
    await script.locator("summary").click();
    const calls = script.getByLabel("Calls");
    const searchRow = calls.locator("li", { hasText: "web.search" });
    await expect(searchRow).toContainText("svelte runes");
    await expect(searchRow).toContainText(/\d[\d.]* credits?/);
    const fetchRow = calls.locator("li", { hasText: "web.fetch" });
    await expect(fetchRow).toContainText(PAGE);
    await expect(fetchRow).toContainText(/from search #\d+/);
    await expect(fetchRow).toContainText(/\d[\d.]* credits?/);
    // The finish lists the page it read.
    await expect(panel.locator(".finish")).toContainText("Added what runes are.");
    const link = panel.getByRole("list", { name: "Sources" }).getByRole("link", { name: "Runes" });
    await expect(link).toHaveAttribute("href", PAGE);
    expect(fake.left()).toBe(0);
  } finally {
    await d.stop();
    await fake.stop();
    await rm(dir, { recursive: true, force: true });
  }
});

test("a connected person's ClaxBot run publishes and replies for them, never for the owner", async ({ page, browser }) => {
  const fake = await fakeMessages();
  const d = await startDaemon({
    bind: "0.0.0.0",
    config: `[sample]\napi_key_env = "CLAX_E2E_UNSET_KEY"\n[bot]\nbase_url = "${fake.base}"\napi_key_env = "CLAX_E2E_BOT_KEY"\n`,
    env: { CLAX_E2E_BOT_KEY: "sk-ant-e2e-not-a-real-key-0000" },
  });
  let sam: Person | undefined;
  try {
    const inv = await invite(d, "Sam");
    test.skip("skip" in inv, "skip" in inv ? inv.skip : "");
    sam = await connect(browser, (inv as { command: string }).command, "Sam");
    const { artifact } = await publish(d.base, d.token, "Greeting", { "index.html": "<main><h2>hi</h2></main>" });
    const aid = artifact.id as string;
    // The owner lets Sam edit the page and send its threads, and turns ClaxBot on for him.
    const samId = (await api(d.base, d.token, "/api/people")).people.find((p: { display_name: string }) => p.display_name === "Sam").public_id as string;
    await page.goto(`${d.base}/`);
    const set = await page.evaluate(async ([id, a]) => {
      const put = (path: string, body: unknown) => fetch(path, { method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
      const r = await put(`/api/people/${id}/rights`, { rights: [
        { type: "clax-artifacts", actions: ["read", "update"], locations: [a] },
        { type: "clax-comments", actions: ["read", "write", "reply", "send"], locations: [a] },
      ] });
      const f = await put(`/api/admin/people/${encodeURIComponent(id)}/flags`, { claxbot: true });
      return [r.status, f.status, r.ok ? "" : await r.text(), f.ok ? "" : await f.text()];
    }, [samId, aid] as const);
    expect(set, set.join(" ")).toEqual([200, 200, "", ""]);

    // Sam asks for a change and sends it to ClaxBot, which publishes v2 and replies.
    const tid = await threadIn(sam.page, aid, "Say hello instead.");
    fake.push(scriptTurn("tu_1", "Say hello", `await clax.files.replace('index.html', 'hi', 'hello');\nconst p = await clax.draft.publish({note: 'Says hello', addresses: ['${tid}']});\nawait clax.threads.reply('${tid}', 'Changed it to say hello.');\nreturn p.version;`, "Changing the greeting."));
    fake.push(finishTurn("Changed the greeting."));
    const run = await sam.page.evaluate(async ([t, a]) => {
      const r = await fetch("/api/bot/runs", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ thread_ids: [t], artifact_id: a }) });
      return { status: r.status, body: await r.text() };
    }, [tid, aid] as const);
    expect(run.status, run.body).toBe(201);
    await expect.poll(async () => (await api(d.base, d.token, `/api/artifacts/${aid}/head`)).version).toBe(2);
    await expect.poll(() => fake.left()).toBe(0);

    // The version is Sam's: its publisher is Sam, not the owner.
    const head = await api(d.base, d.token, `/api/artifacts/${aid}/head`) as { published_by: { name: string; known?: boolean }; owner: { name: string; known?: boolean } };
    console.log(`head: ${JSON.stringify({ version: 2, published_by: head.published_by, owner: head.owner })}`);
    expect(head.published_by).toMatchObject({ name: "Sam", public_id: samId, known: true });

    // In the owner's sidebar the reply reads as ClaxBot's with Sam, its run's person, not as the owner's agent.
    await openArtifact(page, d.base, aid, 2);
    if (!(await page.locator("aside.sidebar").isVisible())) await page.getByRole("button", { name: /Threads/ }).first().click();
    const card = page.locator(`.thread-card[data-thread="${tid}"]`);
    await expect(card).toContainText("Changed it to say hello.");
    await expect(card.locator(".msg.agent .author")).toHaveText(/^@ClaxBot · Sam/);
    await walkthroughShot(page, "claxbot-reply", { clip: card });
  } finally {
    await leave(sam);
    await d.stop();
    await fake.stop();
  }
});
