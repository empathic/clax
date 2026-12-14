// Demo recording only (untracked): the buy flow of claxbot-daemon.spec.ts's first test, with a screenshot per step.
import { mkdir } from "node:fs/promises";
import { join } from "node:path";
import { expect, openArtifact, postThread, publish, startDaemon, test } from "./fixtures";
import { fakeMessages, finishTurn } from "./fake-messages";

const out = process.env.DEMO_OUT!;
test("demo: out of credits, buy, return, meter, ClaxBot runs again", async ({ page }) => {
  await mkdir(out, { recursive: true });
  let n = 0;
  const shot = async (name: string) => { await page.screenshot({ path: join(out, `${String(++n).padStart(2, "0")}-${name}.png`) }); };
  const fake = await fakeMessages([finishTurn("Rounded to cents.")]);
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
    let card = await openCard();
    const clax = card.getByRole("group", { name: "Clax" });
    await expect(clax.getByRole("menuitemradio", { name: /ClaxBot/ })).toHaveAttribute("aria-disabled", "true");
    await expect(clax.getByRole("menuitem", { name: "Buy credits" })).toHaveAttribute("href", "/settings/buy");
    await shot("send-menu-out-of-credits");
    await page.goto(d.base);
    const banner = page.getByRole("alert").filter({ hasText: "This Clax gives no weekly credits." });
    await expect(banner).toBeVisible();
    await shot("gallery-banner-no-credits");
    await banner.getByRole("link", { name: "Buy credits" }).click();
    const pay = page.getByRole("button", { name: "Continue to payment, $10.00" });
    await expect(pay).toBeVisible();
    await shot("buy-page");
    await pay.click();
    await expect(page.getByRole("status").filter({ hasText: "Payment complete. 1,000 credits were added. You now have 1,000 bought credits." })).toBeVisible();
    await expect(page).toHaveURL(`${d.base}/settings/buy`);
    await shot("returned-payment-complete");
    card = await openCard();
    const bot = card.getByRole("group", { name: "Clax" }).getByRole("menuitemradio", { name: /ClaxBot/ });
    await expect(bot).toContainText("1,000 credits left");
    await shot("send-menu-meter-1000-credits");
    await bot.click();
    await card.getByRole("button", { name: "Send to ClaxBot" }).click();
    await expect(page.getByRole("complementary", { name: "ClaxBot" }).locator(".st")).toHaveText("Finished");
    await shot("claxbot-finished");
    await page.goto(d.base);
    await expect(page.getByText("This Clax gives no weekly credits.")).toHaveCount(0);
    await shot("gallery-banner-gone");
  } finally { await d.stop(); await fake.stop(); }
});
