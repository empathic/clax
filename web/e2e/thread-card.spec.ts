// A thread card's own controls on a real daemon: Resolve thread in its
// head and the toast whose Undo reopens it; the composer's one button and
// route line, which say what a press does and who hears of it as the box is
// typed in; long comments clamped behind Show more; older replies folded.
import { test, expect, type Daemon, api, openArtifact, postThread, publishAs, registerSession } from "./fixtures";
import { showThreads } from "./threads-helpers";

let d: Daemon;
test.beforeEach(({ freshDaemon }) => { d = freshDaemon; });

async function fresh(title: string) {
  const s = await registerSession(d.base, d.token, "claude", `card-${title}`);
  const { artifact } = await publishAs(d.base, d.token, s.id, title, { "index.html": "<main><h2>Quarterly goals</h2></main>" });
  return { s, aid: artifact.id };
}
const status = async (aid: string, tid: string) => (await api(d.base, d.token, `/api/artifacts/${aid}/threads/${tid}`)).thread.status as string;

test("Resolve thread sits in the card's head; its toast's Undo puts the thread back open", async ({ page }) => {
  const { aid } = await fresh("Resolve");
  const t = await postThread(d.base, aid, "The goals need a Q4 column.");
  await openArtifact(page, d.base, aid, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  await card.locator("header").getByRole("button", { name: "Resolve thread" }).click();
  await expect.poll(() => status(aid, t.id)).toBe("resolved");
  const toast = page.locator(".toast");
  await expect(toast).toContainText("Thread 1 resolved");
  await toast.getByRole("button", { name: "Undo" }).click();
  await expect.poll(() => status(aid, t.id)).toBe("open");
  await expect(toast).toHaveCount(0);
  await expect(page.locator(`.section-open [data-thread="${t.id}"] header`).getByRole("button", { name: "Resolve thread" })).toBeVisible();
});

test("the composer's one button and its route line say what a press does as the box is typed in", async ({ page }) => {
  const { s, aid } = await fresh("Composer");
  const t = await postThread(d.base, aid, "The goals need a Q4 column.");
  await openArtifact(page, d.base, aid, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  const go = card.locator(".split .go");
  const route = card.locator(".route");
  const box = card.getByRole("combobox", { name: "Reply" });
  // Unsent, with an empty box: Send to the agent the Send menu names.
  await expect(go).toHaveText(s.name ? `Send to @${s.name}` : /^Send to /);
  await expect(route).toHaveText("@ sends it to someone");
  const height = (await card.locator(".cbar").boundingBox())!.height;
  await box.fill("Looks right to me.");
  await expect(go).toHaveText("Reply");
  await expect(route).toHaveText("No one notified · @ sends it");
  await box.fill("@agent add the Q4 column.");
  await expect(go).toHaveText("Reply & send to @agent");
  await expect(route).toContainText("To @agent");
  // Nothing in the row moves as the labels change.
  expect((await card.locator(".cbar").boundingBox())!.height).toBe(height);
  const sent = page.waitForResponse(r => r.url().endsWith(`/threads/${t.id}/comments`));
  await go.click();
  expect((await sent).ok()).toBe(true);
  await expect.poll(async () => (await api(d.base, d.token, `/api/artifacts/${aid}/threads/${t.id}`)).thread.sent_to_agent).toBe(true);
  // Sent: a reply goes to the agent it was sent to, as the daemon routes it.
  await expect(card.locator(".waiting")).toContainText("Sent to @");
  await box.fill("And a Q1 one.");
  await expect(go).toHaveText("Reply");
  await expect(route).toContainText("To @");
});

test("a long comment clamps behind Show more, and older replies fold, both kept through a reload of the list", async ({ page }) => {
  const { aid } = await fresh("Fold");
  const long = Array.from({ length: 14 }, (_, i) => `Line ${i + 1} of a long note about the goals.`).join("\n\n");
  const t = await postThread(d.base, aid, long);
  for (let i = 1; i <= 6; i++) await api(d.base, d.token, `/api/artifacts/${aid}/threads/${t.id}/comments`, { method: "POST", body: JSON.stringify({ body: `Reply ${i}` }) });
  await openArtifact(page, d.base, aid, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  // The first comment and the latest two replies; four folded between.
  await expect(card.locator(".msg .body")).toHaveCount(3);
  const earlier = card.getByRole("button", { name: "4 earlier replies" });
  await expect(earlier).toBeVisible();
  const more = card.locator(".msg").first().getByRole("button", { name: "Show more" });
  await expect(more).toHaveAttribute("aria-expanded", "false");
  await more.click();
  await expect(card.locator(".msg").first().getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");
  await earlier.click();
  await expect(card.locator(".msg .body")).toHaveCount(7);
  // A new reply re-renders the list; what was opened stays open.
  await api(d.base, d.token, `/api/artifacts/${aid}/threads/${t.id}/comments`, { method: "POST", body: JSON.stringify({ body: "Reply 7" }) });
  await expect(card.locator(".msg .body")).toHaveCount(8);
  await expect(card.locator(".msg").first().getByRole("button", { name: "Show less" })).toBeVisible();
});
