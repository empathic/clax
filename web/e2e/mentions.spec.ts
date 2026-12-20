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

test("an agent live on another artifact is listed after this one's, marked elsewhere, and an @ to it says it notifies it and sends it", async ({ page }) => {
  const here = await registerSession(d.base, d.token, "claude", "mentions-here");
  const away = await registerSession(d.base, d.token, "codex", "mentions-away");
  expect(away.name).toBeTruthy();
  const name = away.name!;
  // It is live and at work on another artifact only.
  await publishAs(d.base, d.token, away.id, "Elsewhere", { "index.html": "<main><p>Another page</p></main>" });
  const { artifact } = await publishAs(d.base, d.token, here.id, "Mentions reach", { "index.html": "<main><h2>Quarterly goals</h2></main>" });
  const t = await postThread(d.base, artifact.id, "The goals need a Q4 column.");
  await openArtifact(page, d.base, artifact.id, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  const box = card.getByRole("combobox", { name: "Reply" });
  await box.click();
  await box.pressSequentially("Please @");
  const options = card.getByRole("listbox", { name: "Mention" }).getByRole("option");
  // `@agent`, this artifact's agent, then the one elsewhere.
  await expect(options).toHaveCount(3);
  await expect(options.nth(1)).toContainText(`@${here.name}`);
  await expect(options.nth(2)).toContainText(`@${name}`);
  await expect(options.nth(2)).toContainText("not on this artifact");
  await expect(options.nth(2).locator(".av.away")).toHaveCount(1);
  await box.pressSequentially(name.slice(0, 2));
  await expect(options).toHaveCount(1);
  await page.keyboard.press("Enter");
  await expect(box).toHaveValue(`Please @${name} `);
  await expect(card.locator(".ta-bk mark.ag")).toHaveText(`@${name}`);
  await box.pressSequentially("take this one.");
  await expect(card.locator(".route .rt")).toHaveText(`To @${name}`);
  const go = card.locator(".split .go");
  await expect(go).toHaveText(`Reply & send to @${name}`);
  await go.click();
  await expect(card.locator(".msg .body").last().locator(".mention.ag")).toHaveText(`@${name}`);
  // The daemon sent it there: the agent now watches this artifact, so it is one of its agents.
  await expect.poll(async () => {
    const r = await fetch(`${d.base}/api/artifacts/${artifact.id}`, { headers: { authorization: `Bearer ${d.token}` } });
    return ((await r.json()).artifact.participants.agents as { name?: string | null }[]).map(a => a.name);
  }).toContain(name);
});
