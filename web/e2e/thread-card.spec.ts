// A thread card's own controls on a real daemon: Resolve thread in its
// head and the toast whose Undo reopens it; the composer's one button and
// route line, which say what a press does and who hears of it as the box is
// typed in; long comments clamped behind Show more; older replies folded.
import { test, expect, type Daemon, api, commentModeIn, openArtifact, postThread, publishAs, registerSession } from "./fixtures";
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
  const quiet = await route.evaluate(e => [getComputedStyle(e).color, getComputedStyle(e.querySelector(".rdot")!).backgroundColor].join(" "));
  await box.fill("Looks right to me.");
  await expect(go).toHaveText("Reply");
  await expect(route).toHaveText("No one notified · @ sends it");
  // A quiet line, as muted as the empty box's: no alarm colour, no filled dot.
  const look = () => route.evaluate(e => [getComputedStyle(e).color, getComputedStyle(e.querySelector(".rdot")!).backgroundColor].join(" "));
  expect(await look()).toBe(quiet);
  await box.fill("@agent add the Q4 column.");
  await expect(go).toHaveText("Reply & send to @agent");
  await expect(route).toContainText("To @agent");
  // Nothing in the row is cut as the labels change.
  expect(await go.evaluate(e => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
  expect(await route.locator(".rt").evaluate(e => e.scrollWidth <= e.clientWidth + 1)).toBe(true);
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

/** An agent session named, as the daemon derives it, from a long repository and branch. */
async function longNamed(title: string) {
  const res = await fetch(`${d.base}/api/sessions`, { method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
    body: JSON.stringify({ harness: "claude", harness_session_id: `card-long-${title}`, cwd: "/tmp/launch", repo: "launch-site", branch: "ux/q1-plan-review" }) });
  const s = (await res.json()).session as { id: string; name: string };
  const { artifact } = await publishAs(d.base, d.token, s.id, title, { "index.html": "<main><h2>Quarterly goals</h2></main>" });
  return { s, aid: artifact.id };
}
/** No text in `el` is cut: it is as wide as its words. */
const whole = (el: import("@playwright/test").Locator) => el.evaluate(e => e.scrollWidth <= e.clientWidth + 1);

test("with a long agent name the action row wraps: the route line keeps its words and the button its whole label, inside the card", async ({ page }) => {
  const { s, aid } = await longNamed("Long name");
  expect(s.name.length).toBeGreaterThan(20);
  const t = await postThread(d.base, aid, "The goals need a Q4 column.");
  await openArtifact(page, d.base, aid, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${t.id}"]`);
  await card.locator(".card-head").click();
  const go = card.locator(".split .go");
  const cbar = card.locator(".cbar");
  await expect(go).toHaveText(`Send to @${s.name}`);
  await expect(card.locator(".route")).toHaveText("@ sends it to someone");
  for (const text of ["", "Looks right to me.", `@${s.name} add the Q4 column.`]) {
    await card.getByRole("combobox", { name: "Reply" }).fill(text);
    // Whole, or, wider than the card, on a line of its own and cut at its end only.
    const alone = await cbar.evaluate(e => { const cs = getComputedStyle(e); return Math.abs(e.querySelector(".split")!.getBoundingClientRect().width - (e.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight))) < 1; });
    expect(await whole(go) || (alone && await go.evaluate(e => getComputedStyle(e).textOverflow === "ellipsis"))).toBe(true);
    expect(await whole(card.locator(".route .rt"))).toBe(true);
    const [row, button] = [(await cbar.boundingBox())!, (await go.boundingBox())!];
    expect(button.x).toBeGreaterThanOrEqual(row.x);
    expect(button.x + button.width).toBeLessThanOrEqual(row.x + row.width + 0.5);
  }
  await expect(go).toHaveText(`Reply & send to @${s.name}`);
  await expect(go).toHaveAttribute("title", `Reply & send to @${s.name}`);
});

test("after Enter posts a reply, focus stays in that thread's box, though the post moved its card: the next keys type there, not shortcuts", async ({ page }) => {
  const { aid } = await fresh("Keep focus");
  const older = await postThread(d.base, aid, "The goals need a Q4 column.");
  await postThread(d.base, aid, "And a Q1 one.");
  await openArtifact(page, d.base, aid, 1);
  await showThreads(page);
  const card = page.locator(`.thread-card[data-thread="${older.id}"]`);
  const box = card.getByRole("combobox", { name: "Reply" });
  // A press on a shell control first: every load starts with the keyboard trail tainted (view/trail.ts).
  await card.locator(".card-head").click();
  await box.click();
  await box.pressSequentially("First reply");
  const posted = page.waitForResponse(r => r.url().endsWith(`/threads/${older.id}/comments`));
  await page.keyboard.press("Enter");
  expect((await posted).ok()).toBe(true);
  await expect(card.locator(".msg")).toHaveCount(2);
  await expect(box).toBeFocused();
  await page.keyboard.type("c?");
  await expect(box).toHaveValue("c?");
  await expect(page.getByRole("button", { name: "Comment", exact: true })).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByRole("dialog", { name: /shortcuts/i })).toHaveCount(0);
});

test("a comment posted with the drawer open is marked New on its row until the viewer acts on it", async ({ page }) => {
  const { aid } = await fresh("New mark");
  await postThread(d.base, aid, "An older comment.");
  const frame = await openArtifact(page, d.base, aid, 1);
  await expect(page.locator("div.drawer")).toBeVisible();
  await page.getByRole("tab", { name: /^Timeline/ }).click();
  await page.getByRole("button", { name: "Comment", exact: true }).click();
  await commentModeIn(frame);
  await frame.locator("h2").hover();
  await frame.locator("h2").click();
  await page.locator(".composer textarea").fill("Make this two columns.");
  await page.locator(".composer").getByRole("button", { name: "Post comment" }).click();
  const row = page.locator(".tl-thread.fresh");
  await expect(row).toHaveCount(1);
  await expect(row.locator(".tl-row .fresh-tag")).toHaveText("New");
  // The card unfolded under its row leaves the tag to the row.
  await expect(row.locator(".thread-card")).toHaveCount(1);
  await expect(page.locator(".fresh-tag")).toHaveCount(1);
  // Closing its row by hand is acting on it: the mark goes.
  await row.locator(".tl-row").click();
  await expect(page.locator(".fresh-tag")).toHaveCount(0);
});
