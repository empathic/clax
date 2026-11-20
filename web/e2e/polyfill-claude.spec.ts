// Pages written for claude.ai's runtime, `window.claude.use(name)` (contract
// 0.3.0, web/contract/0.3.0/), keep working in Clax: a version published
// before root contracts declares none and is served as a legacy page, and
// the bridge gives it the `window.claude` polyfill over `window.clax`
// (web/bridge/src/polyfill-claude.ts). No write makes such a version now,
// so each page here is published declaring clax@1.0 and then made one
// published before root contracts (`makeLegacyVersion`, on the daemon's
// database).
// One page per capability family, each written only against
// `window.claude.use` and driven end to end in the viewer, as a viewer and
// the daemon's API see it; and a page that declares `clax@1.0`, which has no
// `window.claude` at all.
import { test, expect, type Daemon, CONTRACT, api, makeLegacyVersion, openArtifact, publishWith, reach } from "./fixtures";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

/** A legacy page: `html` declaring `capabilities`, its version 1 made one
 * published before root contracts. */
async function legacy(title: string, html: string, capabilities: Record<string, unknown>) {
  const made = await publishWith(d.base, d.token, title, html, capabilities);
  await makeLegacyVersion(d, made.artifact.id);
  return made;
}

const page = (title: string, body: string, script: string) =>
  `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title}</title></head><body>${body}<script>\n(async () => {\n${script}\n})();\n</script></body></html>`;

// db: Save writes one note, which the page follows; the daemon's API reads it.
const DB = page("Notes", `<input id="text" aria-label="Note"><button id="save">Save</button><p id="note">none</p><p id="status">waiting</p>`, `
  const db = await window.claude.use("db");
  const status = document.getElementById("status");
  if (!db) { status.textContent = "no db"; return; }
  db.doc("notes/n1").onSnapshot(s => { document.getElementById("note").textContent = s.exists ? s.data().text : "none"; }, e => { status.textContent = "error " + e.code; });
  document.getElementById("save").onclick = () => db.doc("notes/n1").set({ text: document.getElementById("text").value }).then(() => { status.textContent = "saved"; }, e => { status.textContent = e.code; });
  status.textContent = "ready";`);

// room: the tab's own presence and its own event come back to it.
const ROOM = page("Room", `<p id="status">waiting</p><button id="pick">Pick A</button><button id="wave">Wave</button><ul id="peers"></ul><ul id="log"></ul>`, `
  const room = await window.claude.use("room");
  const status = document.getElementById("status");
  if (!room) { status.textContent = "no room"; return; }
  room.onConnection(c => { status.textContent = c ? "connected" : "offline"; });
  room.onPeers(change => {
    document.getElementById("peers").replaceChildren(...change.peers.map(p => Object.assign(document.createElement("li"), { textContent: (p.sameTab ? "this tab" : "another tab") + ": " + (p.presence.pick ?? "nothing") })));
  });
  room.on("reaction", m => { document.getElementById("log").append(Object.assign(document.createElement("li"), { textContent: "wave from " + (m.sameTab ? "this tab" : "another tab") })); });
  document.getElementById("pick").onclick = () => room.presence({ pick: "A" });
  document.getElementById("wave").onclick = () => room.emit("reaction", { kind: "wave" });`);

// comments: the page's button opens the shell's composer on its card; a
// write of the page's own is refused under `composer_only`.
const COMMENTS = page("Board", `<main><section id="card"><h2>Quarterly goals</h2><button id="comment">Comment on this card</button> <button id="note">Add a note</button></section></main><p id="status">waiting</p>`, `
  const comments = await window.claude.use("comments");
  const status = document.getElementById("status");
  if (!comments) { status.textContent = "no comments"; return; }
  const card = document.getElementById("card");
  document.getElementById("comment").onclick = async () => { status.textContent = JSON.stringify(await comments.openComposer({ element: card })); };
  document.getElementById("note").onclick = async () => {
    try { await comments.create({ anchor: await comments.anchorFor(card), text: "From the page." }); status.textContent = "created"; } catch (e) { status.textContent = e.code; }
  };
  status.textContent = "ready";`);

// assets: Upload stores a PNG the page draws, and shows it from the URL
// `claude.assetUrl` builds from its ID.
const ASSETS = page("Gallery", `<button id="upload">Upload</button><img id="shown" alt="The uploaded image"><p id="status">waiting</p>`, `
  const assets = await window.claude.use("assets");
  const status = document.getElementById("status");
  if (!assets) { status.textContent = "read-only"; return; }
  document.getElementById("upload").onclick = async () => {
    const c = document.createElement("canvas"); c.width = 40; c.height = 20;
    const g = c.getContext("2d"); g.fillStyle = "#c2410c"; g.fillRect(0, 0, 40, 20);
    const blob = await new Promise(r => c.toBlob(r, "image/png"));
    try {
      const up = await assets.upload(blob);
      const img = document.getElementById("shown");
      img.onload = async () => { status.textContent = JSON.stringify({ loaded: img.naturalWidth, files: (await assets.list()).usage.files, type: up.contentType }); };
      img.src = window.claude.assetUrl(up.id);
    } catch (e) { status.textContent = e.code; }
  };
  status.textContent = "ready";`);

// user: who the viewer is, as the owner sees their own page.
const USER = page("Who", `<pre id="facts">waiting</pre>`, `
  const user = await window.claude.use("user");
  const facts = document.getElementById("facts");
  if (!user) { facts.textContent = "no user"; return; }
  const id = await user.id();
  facts.textContent = JSON.stringify({ isOwner: await user.isOwner(), canEdit: await user.canEdit(), idShape: /^u_[0-9a-f]{22}$/.test(id), meIsId: (await user.me()).id === id });`);

test("db: a legacy page writes and follows its documents through window.claude", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill db", DB, { db: {} });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText("ready");
  await f.getByRole("textbox", { name: "Note" }).fill("Buy milk");
  await f.getByRole("button", { name: "Save" }).click();
  await expect(f.locator("#status")).toHaveText("saved");
  await expect(f.locator("#note")).toHaveText("Buy milk");
  const { doc } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/docs/notes/n1`) as { doc: { data: unknown } };
  expect(doc.data).toEqual({ text: "Buy milk" });
  // The namespace use() resolves is window.clax's own.
  expect(await f.evaluate(async () => {
    const w = window as unknown as { claude: { use(n: string): Promise<unknown> }; clax: { db: unknown } };
    return (await w.claude.use("db")) === w.clax.db;
  })).toBe(true);
});

test("room: a legacy page's presence and events come back to it through window.claude", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill room", ROOM, { room: { topics: { reaction: "interact" } } });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText("connected");
  await expect(f.locator("#peers")).toHaveText("this tab: nothing");
  await f.getByRole("button", { name: "Pick A" }).click();
  await expect(f.locator("#peers")).toHaveText("this tab: A");
  await f.getByRole("button", { name: "Wave" }).click();
  await expect(f.locator("#log")).toHaveText("wave from this tab");
});

test("comments: a legacy page opens the composer through window.claude, and its own write is refused", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill comments", COMMENTS, { comments: { composer_only: true } });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText("ready");
  await f.getByRole("button", { name: "Comment on this card" }).click();
  await expect(f.locator("#status")).toHaveText(JSON.stringify({ opened: true }));
  const composer = p.locator(".composer");
  await expect(composer.locator(".composer-quote")).toContainText("Quarterly goals");
  const post = composer.getByRole("button", { name: "Post comment" });
  await composer.locator("textarea").fill("Split this card in two.");
  await post.click();
  await expect(post).toHaveCount(0);
  await expect.poll(async () => {
    const { threads } = await (await fetch(`${d.base}/api/artifacts/${artifact.id}/threads`)).json() as { threads: { anchor: { selector?: string }; comments: { body: string }[] }[] };
    return threads.map(t => [t.anchor.selector, t.comments.map(c => c.body)]);
  }).toEqual([["#card", ["Split this card in two."]]]);
  await reach(p, f.getByRole("button", { name: "Add a note" }));
  await f.getByRole("button", { name: "Add a note" }).click();
  await expect(f.locator("#status")).toHaveText("not_granted");
  await expect(p.getByRole("dialog")).toHaveCount(0);
});

test("assets: a legacy page uploads through window.claude and shows the asset from claude.assetUrl", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill assets", ASSETS, { assets: {} });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText("ready");
  await f.getByRole("button", { name: "Upload" }).click();
  await expect(f.locator("#status")).toHaveText(JSON.stringify({ loaded: 40, files: 1, type: "image/png" }));
  const { assets } = await api(d.base, d.token, `/api/artifacts/${artifact.id}/assets`) as { assets: unknown[] };
  expect(assets).toHaveLength(1);
});

test("user: a legacy page reads who the viewer is through window.claude", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill user", USER, { user: {} });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#facts")).not.toHaveText("waiting");
  expect(JSON.parse((await f.locator("#facts").textContent())!)).toEqual({ isOwner: true, canEdit: true, idShape: true, meIsId: true });
});

// self: Save publishes the page itself, which a legacy page cannot.
const SELF = page("Self", `<button id="save">Save</button><p id="status">waiting</p>`, `
  const self = await window.claude.use("self");
  const status = document.getElementById("status");
  if (!self) { status.textContent = "no self"; return; }
  document.getElementById("save").onclick = () => self.publish("<!doctype html><html><body><p>saved</p></body></html>").then(() => { status.textContent = "saved"; }, e => { status.textContent = e.code; });
  status.textContent = "ready";`);

test("self: a legacy page's own publish rejects invalid_content, and its writer is told an agent must move it to clax@1.0", async ({ page: p }) => {
  const { artifact } = await legacy("Polyfill self", SELF, { artifact: {} });
  const f = await openArtifact(p, d.base, artifact.id, 1);
  await expect(f.locator("#status")).toHaveText("ready");
  await reach(p, f.getByRole("button", { name: "Save" }));
  await f.getByRole("button", { name: "Save" }).click();
  await expect(f.locator("#status")).toHaveText("invalid_content");
  await expect(p.locator(".banner.notice")).toContainText("This version predates page contracts, so the page cannot save a new version of itself from it: an agent must first move it to clax@1.0.");
  const { artifact: after } = await api(d.base, d.token, `/api/artifacts/${artifact.id}`) as { artifact: { current_version: number } };
  expect(after.current_version).toBe(1);
});

// What a page's first script sees of the two globals.
const GLOBALS = `<!doctype html><html lang="en"><head><title>Globals</title><script>
  window.seen = JSON.stringify({ claude: "claude" in window, clax: typeof (window.clax && window.clax.db.onAvailable) });
</script></head><body><p id="out"></p><script>document.getElementById("out").textContent = window.seen;</script></body></html>`;

test("a page that declares clax@1.0 has no window.claude; one published before root contracts has both", async ({ page: p }) => {
  const declared = await publishWith(d.base, d.token, "Declared", GLOBALS, {}, CONTRACT);
  let f = await openArtifact(p, d.base, declared.artifact.id, 1);
  await expect(f.locator("#out")).toHaveText(JSON.stringify({ claude: false, clax: "function" }));
  const old = await legacy("Legacy", GLOBALS, {});
  f = await openArtifact(p, d.base, old.artifact.id, 1);
  await expect(f.locator("#out")).toHaveText(JSON.stringify({ claude: true, clax: "function" }));
});
