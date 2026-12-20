// An agent's card: the working strip's name, the top bar's roster token and
// the people panel's agent name each open one small card about the agent
// (its name, whose it is, its harness, its branch for its own person, how
// long its session has been live, what it works on and the threads it
// holds). While it is open the roster is lit and the agent's token ringed;
// Escape closes it and gives focus back; "here now ↑" opens the people
// panel on the agent's row; opened from the panel it lies over it and
// closes back to it; a thread it names opens that thread.
import { test, expect, type Daemon, openArtifact, postThread, publishAs, setWorking } from "./fixtures";
import { showThreads } from "./threads-helpers";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });
const PAGE = "<main><h2>Quarterly goals</h2></main>";

test("an agent's card opens from the strip, the roster and the people panel, and lights the roster", async ({ page }) => {
  const res = await fetch(`${d.base}/api/sessions`, {
    method: "POST", headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
    body: JSON.stringify({ harness: "claude", harness_session_id: `card-${Math.random().toString(36).slice(2)}`, cwd: "/tmp/cardrepo", repo: "cardrepo", branch: "ux/card-e2e" }),
  });
  expect(res.ok).toBe(true);
  const s = (await res.json()).session as { id: string; name?: string | null };
  const n = s.name ?? "cardrepo-card-e2e";
  const { artifact } = await publishAs(d.base, d.token, s.id, "Card", { "index.html": PAGE });
  const t = await postThread(d.base, artifact.id, "@agent two columns");
  await setWorking(d.base, d.token, s.id, artifact.id, { thread_ids: [t.id] });
  await openArtifact(page, d.base, artifact.id, 1);
  await showThreads(page);

  // From the working strip.
  const name = page.locator(".strip .strip-name");
  await expect(name).toHaveText(`@${n}`);
  await name.click();
  const card = page.locator(".agent-card");
  await expect(card).toBeVisible();
  await expect(card.locator("h3")).toHaveText(`@${n}`);
  await expect(card.locator(".who")).toContainText("Your agent · Claude Code · here now ↑");
  await expect(card.locator(".now")).toContainText("Working on #1");
  await expect(card.locator("dl")).toContainText("Branch");
  await expect(card.locator("dd.branch")).toHaveText("ux/card-e2e");
  await expect(card.locator("dl")).toContainText("Session");
  await expect(page.locator("button.who")).toHaveClass(/\blit\b/);
  await expect(page.locator(".topbar .tok.a.ring")).toHaveCount(1);
  await expect(card).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  await expect(name).toBeFocused();
  await expect(page.locator("button.who")).not.toHaveClass(/\blit\b/);
  await expect(page.locator(".topbar .tok.ring")).toHaveCount(0);

  // From the roster's token; "here now ↑" opens the people panel on its row, still ringed.
  // The agent works, so its token is the button after the roster.
  await page.locator(`.topbar button.who-work`).click();
  await expect(card).toBeVisible();
  await expect(page.locator(".people")).toHaveCount(0);
  await card.getByRole("button", { name: "here now ↑" }).click();
  await expect(card).toHaveCount(0);
  const panel = page.locator(".people");
  await expect(panel).toBeVisible();
  await expect(panel.locator(".prow.agent.on button.aname")).toBeFocused();
  await expect(page.locator(".topbar .tok.a.ring")).toHaveCount(1);

  // From the panel: the card lies over it and closes back to it.
  await panel.locator(".prow.agent.on button.aname").click();
  await expect(card).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(card).toHaveCount(0);
  await expect(panel).toBeVisible();
  await expect(panel.locator(".prow.agent.on button.aname")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);

  // A thread it names opens that thread; a press outside closes it.
  await name.click();
  await card.locator(".now .tref").click();
  await expect(card).toHaveCount(0);
  await expect(page.locator(`.thread-card[data-thread="${t.id}"]`)).toHaveClass(/\bselected\b/);
  await name.click();
  await expect(card).toBeVisible();
  await page.locator(".topbar").click({ position: { x: 4, y: 4 } });
  await expect(card).toHaveCount(0);
});
