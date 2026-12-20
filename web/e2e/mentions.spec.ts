// @mentions in a thread card on a real daemon: typing @ opens the list
// under the box, saying what an @ does; a pick completes the name, which is
// highlighted as typed, names the button's send, and shows marked in the
// posted comment.
import { test, expect, type Daemon, openArtifact, postThread, publishAs, registerSession } from "./fixtures";
import { showThreads } from "./threads-helpers";

let d: Daemon;
test.beforeEach(({ freshDaemon }) => { d = freshDaemon; });

test("typing @ in a reply lists who can be named; a pick completes it, highlighted, and the posted comment marks it", async ({ page }) => {
  const s = await registerSession(d.base, d.token, "claude", "mentions");
  const { artifact } = await publishAs(d.base, d.token, s.id, "Mentions", { "index.html": "<main><h2>Quarterly goals</h2></main>" });
  const t = await postThread(d.base, artifact.id, "The goals need a Q4 column.");
  await openArtifact(page, d.base, artifact.id, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  const box = card.getByRole("combobox", { name: "Reply" });
  await box.click();
  await box.pressSequentially("Please @");
  await expect(box).toHaveAttribute("aria-expanded", "true");
  const list = card.getByRole("listbox", { name: "Mention" });
  await expect(card.locator(".mm-h").first()).toHaveText("Mention to notify. An agent gets the thread.");
  await expect(list.getByRole("option").first()).toContainText("@agent");
  await box.pressSequentially("ag");
  await page.keyboard.press("Enter");
  await expect(box).toHaveValue("Please @agent ");
  await expect(box).toHaveAttribute("aria-expanded", "false");
  await expect(card.locator(".ta-bk mark.ag")).toHaveText("@agent");
  await box.pressSequentially("add it.");
  const go = card.locator(".split .go");
  await expect(go).toHaveText("Reply & send to @agent");
  await go.click();
  await expect(card.locator(".msg .body").last().locator(".mention.ag")).toHaveText("@agent");
});
