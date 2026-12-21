// Sample pages written against Clax's page contract 1.0 (web/e2e/pages/*.html),
// each reaching its capabilities through `window.clax`, run in Clax. Each page
// is published as is, declaring `clax@1.0` and what its capabilities need.
// The checks use only what a viewer and the page can observe: the page's own
// text, the shell's roles and labels, downloads, and the daemon's API.
// Pages written for claude.ai's runtime are polyfill-claude.spec.ts's.
import { readdirSync, readFileSync } from "node:fs";
import { type Frame, type Page } from "@playwright/test";
import { test, expect, type Daemon, CONTRACT, api, approve, contentFrame, namedViewer, openArtifact, publishWith, reach, nameField } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const dir = new URL("./pages/", import.meta.url);
const html = (file: string) => readFileSync(new URL(file, dir), "utf8");

/** Pages in web/e2e/pages that are not sample pages but deliberate misuse
 * for artifact.spec.ts (publishing on load, publishing in a burst). */
const MISUSE = ["publish-burst.html", "publish-on-load.html"];
/** Pages that print the agents' working state (`comments.working()`), which working.spec.ts checks. */
const EXTENSIONS = ["working-cap.html"];
/** Pages in web/e2e/pages that stand in for an agent's page in the shell's
 * screenshots (scenes.ts): no capabilities, so no contract case. */
const SHOTS = ["sample-report.html"];

/** The content frame's URL: on the artifact's own origin. */
const frameUrl = (id: string) => new RegExp(`^http://${id}\\.localhost:\\d+/_clax/v/1/$`);

/** `page`, when set, makes the published page from the file (the file as
 * is, otherwise). */
type Case = { caps: Record<string, unknown>; page?(): Promise<string>; check(f: Frame, page: Page, id: string): Promise<void> };

/** Writes a document with the token, as an agent or script would. */
async function seed(id: string, path: string, data: Record<string, unknown>) {
  const res = await fetch(`${d.base}/api/artifacts/${id}/docs/${path}`, {
    method: "PUT", headers: { "content-type": "application/json", authorization: `Bearer ${d.token}` },
    body: JSON.stringify({ data }),
  });
  return res.status;
}

/** The name of the viewer the `who.html` case made for its current run. */
let wren = "";

const CASES: Record<string, Case> = {
  "permissions.html": {
    caps: { comments: {}, db: {} },
    async check(f, page) {
      await expect(f.locator("#state")).toHaveText(JSON.stringify({ db: "granted", user: "granted", comments: "prompt" }));
      await f.locator("#ask").click();
      await page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true }).click();
      await expect(f.locator("#state")).toHaveText(JSON.stringify({ db: "granted", user: "granted", comments: "granted" }));
    },
  },
  "tracker.html": {
    caps: { db: { rules: [{ path: "settings", write: "admin" }] }, user: {} },
    async check(f, page, id) {
      await expect(f.locator("#status")).toHaveText("tasks 2");
      await f.getByRole("textbox", { name: "New task" }).fill("Ship v1");
      await f.getByRole("button", { name: "Add" }).click();
      await expect(f.locator("#tasks li")).toHaveText(["Seeded one", "Seeded two", "Ship v1"]);
      await f.getByRole("textbox", { name: "Private note" }).fill("mine");
      await f.locator("#save-note").click();
      await expect(f.locator("#status")).toHaveText("note saved");
      await f.locator("#lock").click();
      await expect(f.locator("#status")).toHaveText("locked");
      await page.reload();
      const again = await contentFrame(page, id, 1);
      await expect(again.getByRole("textbox", { name: "Private note" })).toHaveValue("mine");
    },
  },
  "poll.html": {
    caps: { artifact: {} },
    async check(f, page, id) {
      await expect(f.locator("#count")).toHaveText("0");
      await f.locator("#vote").click();
      await expect((await contentFrame(page, id, 2)).locator("#count")).toHaveText("1");
    },
  },
  "downloads.html": {
    caps: { downloads: {} },
    async check(f, page) {
      await f.locator("#csv").click();
      const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("dialog").getByRole("button", { name: "Save" }).click()]);
      expect(download.suggestedFilename()).toBe("q3 report.csv");
      await expect(f.locator("#status")).toHaveText("saved");
      // A type outside the contract's allowlist is refused without a prompt.
      await reach(page, f.locator("#exe"));
      await f.locator("#exe").click();
      await expect(f.locator("#status")).toHaveText("rejected_extension");
      await expect(page.getByRole("dialog")).toHaveCount(0);
    },
  },
  "who.html": {
    caps: { user: { scopes: ["profile"] } },
    // Another viewer, named, whom the owner's search finds by name. The name
    // is new on every run, so a repeated run on the same daemon finds one.
    async page() {
      wren = `Wren ${Math.random().toString(36).slice(2, 10)}`;
      const other = await namedViewer(d.base, wren);
      return html("who.html").replace('data-other="u_ffffffffffffffffffffff"', `data-other="${other}"`).replace('data-find=""', `data-find="${wren}"`);
    },
    async check(f) {
      await expect(f.locator("#facts")).not.toHaveText("waiting");
      expect(JSON.parse((await f.locator("#facts").textContent())!)).toEqual({
        isOwner: true, canEdit: true, dataWrite: true, filesWrite: true, idShape: true,
        name: "", meResolved: "", isMe: true, stranger: "", other: wren, search: 1,
      });
    },
  },
  "gallery.html": {
    caps: { assets: {}, db: {} },
    // Each step is a chain: the click, the canvas's PNG (an idle task in
    // Chromium, put off up to 1 s on a busy renderer), the upload, then the
    // image's load and a listing; the removal is two deletes. The daemon's
    // own listing marks where a chain is, so each wait is on one part of it.
    async check(f, page, id) {
      const stored = async () => ((await api(d.base, d.token, `/api/artifacts/${id}/assets`)) as { assets: unknown[] }).assets.length;
      await expect(f.locator("#status")).toHaveText("ready");
      await f.locator("#upload").click();
      await expect.poll(stored).toBe(1);
      await expect(f.locator("#status")).toHaveText(JSON.stringify({ loaded: 40, files: 1, type: "image/png" }));
      await reach(page, f.locator("#remove"));
      await f.locator("#remove").click();
      await expect.poll(stored).toBe(0);
      await expect(f.locator("#status")).toHaveText(JSON.stringify({ first: true, second: false }));
    },
  },
  "sample.html": {
    caps: { sample: {} },
    async check(f) {
      await expect(f.locator("#status")).toHaveText("unavailable");
      await expect(f.locator("#ask")).toBeHidden();
    },
  },
  "room.html": {
    caps: { room: { topics: { reaction: "interact" } } },
    async check(f) {
      await expect(f.locator("#status")).toHaveText("connected");
      await expect(f.locator("#count")).toHaveText("1");
      await f.locator("#pick-a").click();
      await expect(f.locator("#peers")).toHaveText("this tab: A");
      await f.locator("#wave").click();
      await expect(f.locator("#log")).toHaveText("wave from this tab");
    },
  },
  "board.html": {
    caps: { comments: { customAnchors: true } },
    async check(f, page, id) {
      // create: the viewer's consent, asked once, then a write as the viewer.
      await f.locator(".note").click();
      await page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true }).click();
      await expect(f.locator("#status")).toHaveText("created string");
      // The strict tier: a write within 5.5 s of input to the shell is
      // refused, with nothing written. The shell input is a click in the name
      // field just before, so the refusal does not depend on how long the
      // steps since Allow took.
      await (await nameField(page)).click();
      await page.getByRole("dialog", { name: "People and agents" }).getByRole("button", { name: "Close" }).click();
      await reach(page, f.locator(".note"));
      await f.locator(".note").click();
      await expect(f.locator("#status")).toHaveText("shell_input_recent");
      // customAnchors: in comment mode the page's own click composes on its shape.
      const post = page.getByRole("button", { name: "Post comment" });
      await page.getByRole("button", { name: "Comment", exact: true }).click();
      await expect(f.locator("#status")).toHaveText("mode true");
      await reach(page, f.locator("#canvas"));
      await f.locator("#canvas").click({ position: { x: 50, y: 50 } });
      await expect(page.getByText("Red square")).toBeVisible();
      await page.locator(".composer textarea").fill("Make it blue.");
      await post.click();
      // Posted, and the composer closed: a page's openComposer while one is
      // open closes it instead (shell/src/caps/comments.ts).
      await expect(post).toHaveCount(0);
      // Out of comment mode, openComposer: the composer opens on the card; the viewer posts.
      await page.getByRole("button", { name: "Comment", exact: true }).click();
      await expect(f.locator("#status")).toHaveText("mode false");
      await reach(page, f.locator(".comment"));
      await f.locator(".comment").click();
      await expect(f.locator("#status")).toContainText('"opened":true');
      await expect(post).toBeVisible();
      await page.locator(".composer textarea").fill("Split this card in two.");
      await post.click();
      await expect(post).toHaveCount(0);
      type Thread = { anchor: { kind: string; quote?: string | null; custom_name?: string | null }; comments: { body: string; via_page: boolean }[] };
      await expect.poll(async () => {
        const body = await (await fetch(`${d.base}/api/artifacts/${id}/threads`)).json() as { threads: Thread[] };
        return body.threads.map(t => [t.anchor.kind, t.anchor.custom_name ?? t.anchor.quote ?? "", t.comments.map(c => [c.body, c.via_page])]);
      }).toEqual([
        [expect.any(String), expect.stringContaining("Quarterly goals"), [["Looks right to me.", true]]],
        ["custom", "shape-red", [["Make it blue.", false]]],
        [expect.any(String), expect.stringContaining("Quarterly goals"), [["Split this card in two.", false]]],
      ]);
    },
  },
};

test("every sample page is a plain clax@1.0 page with a case here", () => {
  const files = readdirSync(dir).filter(n => n.endsWith(".html") && !MISUSE.includes(n) && !SHOTS.includes(n) && !EXTENSIONS.includes(n)).sort();
  expect(files).toEqual(Object.keys(CASES).sort());
  for (const file of files) {
    const src = html(file);
    expect(src, file).not.toMatch(/claude/i);
    expect(src, file).toMatch(/^<!doctype html>/);
    expect(src, file).toMatch(/<title>[^<]+<\/title>/);
    expect(src, file).toContain(':root:not([data-theme="light"])');
    expect(src, file).toContain(':root[data-theme="dark"]');
    expect(src, file).toMatch(/\bclax\b/);
  }
});

{
  for (const [file, c] of Object.entries(CASES)) {
    // who.html reads the owner's name, unset only on a daemon of its own
    // (the owner is one viewer per daemon, and other tests name it).
    const run = async (page: Page) => {
      const src = c.page ? await c.page() : html(file);
      const { artifact } = await publishWith(d.base, d.token, `${file}`, src, c.caps, CONTRACT);
      // The owner approves what the page declares, as from the approval bar.
      await approve(d.base, d.token, artifact.id);
      if (file === "tracker.html") {
        expect(await seed(artifact.id, "tasks/a", { title: "Seeded one", created: 1 })).toBe(200);
        expect(await seed(artifact.id, "tasks/b", { title: "Seeded two", created: 2 })).toBe(200);
      }
      const f = await openArtifact(page, d.base, artifact.id, 1);
      expect(f.url()).toMatch(frameUrl(artifact.id));
      await c.check(f, page, artifact.id);
    };
    if (file === "who.html") test(`${file} runs`, async ({ page, freshDaemon }) => { d = freshDaemon; await run(page); });
    else test(`${file} runs`, async ({ page }) => run(page));
  }
}

