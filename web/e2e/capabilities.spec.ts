import { test, expect, type Daemon, CONTRACT, reach, contentFrame, openArtifact, publishWith } from "./fixtures";
import { guestOn, hostedDaemon, ownerOf, shareByLink } from "./hosted-helpers";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const PROBE = `<!doctype html><html><head><title>Probe</title></head><body><pre id="out">waiting</pre><script>
(async () => {
  let duringScript = false;
  clax.permissions.available.then(() => { duringScript = true; });
  const sync = duringScript;
  const names = ["permissions", "db", "artifact", "user", "downloads", "comments", "assets", "room", "sample"];
  const out = { sync, absent: ["self", "files", "mcp", "nonsense"].filter(n => n in clax), prompts: 0 };
  for (const n of names) {
    const ns = clax[n];
    out[n] = (await ns.available) ? Object.keys(ns).sort().join(",") : null;
    out[n + "Frozen"] = Object.isFrozen(ns);
  }
  document.getElementById("out").textContent = JSON.stringify(out);
})();
</script></body></html>`;

const PERMS = `<!doctype html><html><head><title>Perms</title></head><body>
<button id="ask">Ask</button><pre id="out">waiting</pre><script>
(async () => {
  const perm = clax.permissions;
  const out = document.getElementById("out");
  out.textContent = JSON.stringify({ comments: await perm.state("comments"), all: await perm.state() });
  document.getElementById("ask").onclick = async () => { out.textContent = JSON.stringify(await perm.request(["comments"])); };
})();
</script></body></html>`;

test(`available answers asynchronously, true for declared names; every namespace is frozen, and claude.ai-only names are absent`, async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, `Probe`, PROBE, { db: {}, artifact: {}, comments: { composer_only: true } }, CONTRACT);
  const frame = await openArtifact(page, d.base, artifact.id, 1);
  await expect(frame.locator("#out")).not.toHaveText("waiting");
  const out = JSON.parse(await frame.locator("#out").textContent() ?? "{}");
  expect(out).toMatchObject({
    sync: false, absent: [],
    permissions: "request,state", db: "artifact,collection,doc", artifact: "edit,publish,sync",
    comments: "anchorFor,canSendToClaude,create,customAnchors,delete,onWorking,openComposer,reply,resolve,sendToClaude,working",
    user: "avatarUrl,can,canEdit,email,id,isOwner,me,name,profiles,search", downloads: null, assets: null, room: null, sample: null,
    permissionsFrozen: true, dbFrozen: true, roomFrozen: true,
  });
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test(`permissions.request shows one dialog; a denial is final for the load, a grant persists`, async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, `Perms`, PERMS, { comments: {}, db: {} }, CONTRACT);
  let frame = await openArtifact(page, d.base, artifact.id, 1);
  await expect(frame.locator("#out")).toHaveText(JSON.stringify({ comments: "prompt", all: { db: "granted", user: "granted", comments: "prompt" } }));
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await frame.locator("#ask").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("post comments on this artifact under your name");
  await dialog.getByRole("button", { name: "Don't allow" }).click();
  await expect(frame.locator("#out")).toHaveText(JSON.stringify({ comments: "denied" }));
  await reach(page, frame.locator("#ask"));
  await frame.locator("#ask").click();
  await expect(frame.locator("#out")).toHaveText(JSON.stringify({ comments: "denied" }));
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.reload();
  frame = await contentFrame(page, artifact.id, 1);
  await expect(frame.locator("#out")).toHaveText(JSON.stringify({ comments: "prompt", all: { db: "granted", user: "granted", comments: "prompt" } }));
  await frame.locator("#ask").click();
  await page.getByRole("dialog").getByRole("button", { name: "Allow", exact: true }).click();
  await expect(frame.locator("#out")).toHaveText(JSON.stringify({ comments: "granted" }));
  await page.reload();
  frame = await contentFrame(page, artifact.id, 1);
  await expect(frame.locator("#out")).toContainText('"comments":"granted"');
});

// A viewer who is not the owner: a hosted daemon's guest on a page shared by
// link (a local daemon frames pages for the owner alone).
test("a guest's view: assets is unavailable without the token", async ({ page, browser }) => {
  const html = `<!doctype html><html><head><title>L</title></head><body><pre id="out">waiting</pre><script>
    clax.assets.available.then(ok => { document.getElementById("out").textContent = ok ? "available" : "unavailable"; });
  </script></body></html>`;
  const { d: h, origin } = await hostedDaemon();
  try {
    const { artifact } = await publishWith(h.base, h.token, "Guest assets", html, { assets: {} }, CONTRACT);
    await shareByLink(await ownerOf(browser, origin), artifact.id);
    const { frame } = await guestOn(browser, origin, artifact.id);
    await expect(frame.locator("#out")).toHaveText("unavailable");
  } finally {
    await h.stop();
  }
  // The owner's own view has it.
  const { artifact } = await publishWith(d.base, d.token, "Own assets", html, { assets: {} }, CONTRACT);
  const mine = await openArtifact(page, d.base, artifact.id, 1);
  await expect(mine.locator("#out")).toHaveText("available");
});
