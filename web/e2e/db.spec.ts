import { test, expect, type Daemon, CONTRACT, openArtifact, publishWith } from "./fixtures";
import { hostedDaemon, memberOf, openAt, ownerOf, rightsOn } from "./hosted-helpers";

let d: Daemon;
test.beforeEach(({ daemon }) => { d = daemon; });

const BOARD = `<!doctype html><html><head><title>Board</title></head><body>
<button id="add">Add</button><button id="lock">Lock</button>
<pre id="out">waiting</pre><pre id="lockout"></pre><pre id="err"></pre><pre id="grammar"></pre>
<script>
// Whether the shell has told this page of a document's change from its
// event stream (\`db/changed\` with a path) yet.
let told = false;
addEventListener("message", e => {
  const m = e.data;
  if (m && m.type === "clax:event" && m.ns === "db" && m.topic === "changed" && m.data && m.data.path) told = true;
});
(async () => {
  const db = clax.db;
  await db.available;
  const out = document.getElementById("out");
  db.collection("cards").orderBy("at").onSnapshot(s => {
    out.textContent = JSON.stringify({ n: s.size, told, changes: s.docChanges().map(c => c.type) });
  }, e => { document.getElementById("err").textContent = "snapshot:" + e.code; });
  document.getElementById("add").onclick = () => db.collection("cards").add({ at: Date.now() })
    .catch(e => { document.getElementById("err").textContent = e.code; });
  document.getElementById("lock").onclick = async () => {
    const r = await db.doc("locks/editor").acquire({ holder: String(Math.random()), ttlMs: 60000 });
    document.getElementById("lockout").textContent = String(r.acquired);
  };
  try { db.doc("cards"); } catch (e) { document.getElementById("grammar").textContent = e instanceof TypeError ? "TypeError" : "other"; }
})();
</script></body></html>`;

test("a write in one tab reaches the other tab's onSnapshot through the event stream", async ({ browser }) => {
    const { artifact } = await publishWith(d.base, d.token, "Board", BOARD, { db: {} }, CONTRACT);
    const ctx = await browser.newContext();
    const [pa, pb] = [await ctx.newPage(), await ctx.newPage()];
    const a = await openArtifact(pa, d.base, artifact.id, 1);
    const b = await openArtifact(pb, d.base, artifact.id, 1);
    await expect(a.locator("#out")).toHaveText(JSON.stringify({ n: 0, told: false, changes: [] }));
    await expect(b.locator("#out")).toHaveText(JSON.stringify({ n: 0, told: false, changes: [] }));
    await expect(a.locator("#grammar")).toHaveText("TypeError");
    await a.locator("#add").click();
    await expect(b.locator("#out")).toContainText('"n":1');
    const seen = JSON.parse((await b.locator("#out").textContent())!);
    expect(seen.changes).toEqual(["added"]);
    // Pushed, not polled: the snapshot with the card came after the shell
    // passed on the card's change from its event stream (a page whose
    // shell's stream is up polls nothing, bridge/src/caps/origin.ts).
    expect(seen.told).toBe(true);
    await a.locator("#lock").click();
    await expect(a.locator("#lockout")).toHaveText("true");
    await b.locator("#lock").click();
    await expect(b.locator("#lockout")).toHaveText("false");
    await ctx.close();
});

const PROBE = `<!doctype html><html><head><title>Probe</title></head><body><p id="p">probe</p></body></html>`;

/** Runs `fn(db, arg)` in the frame's page with its `db` namespace. */
type Db = { readonly available: Promise<boolean> };
async function withDb<T>(f: import("@playwright/test").Frame, fn: string, arg: unknown = null): Promise<T> {
  return f.evaluate(async ([body, a]) => {
    const db = (window as unknown as { clax: { db: Db } }).clax.db;
    await db.available;
    return new Function("db", "arg", `return (async () => { ${body} })()`)(db, a);
  }, [fn, arg] as const);
}

async function publicId(page: import("@playwright/test").Page): Promise<string> {
  return page.evaluate(async () => (await (await fetch("/api/viewers/me")).json()).viewer.public_id as string);
}

test("get, update and delete round trip, and a where + limit query", async ({ page }) => {
    const { artifact } = await publishWith(d.base, d.token, "Probe", PROBE, { db: {} }, CONTRACT);
    const f = await openArtifact(page, d.base, artifact.id, 1);
    const r = await withDb<unknown>(f, `
      const t = db.doc("tasks/t1");
      const out = [];
      out.push((await t.get()).exists);
      await t.set({ title: "Ship", n: 1 });
      out.push((await t.get()).data());
      await t.update({ n: 2, done: true });
      out.push((await t.get()).data());
      await t.delete();
      const gone = await t.get();
      out.push([gone.exists, gone.data() === undefined]);
      for (let i = 1; i <= 6; i++) await db.doc("tasks/q" + i).set({ n: i, kind: i % 2 ? "odd" : "even" });
      const q = await db.collection("tasks").where("kind", "==", "odd").where("n", ">", 1).orderBy("n", "desc").limit(1).get();
      out.push(q.docs.map(d => [d.id, d.data().n]));
      const all = await db.collection("tasks").where("n", "in", [2, 4]).get();
      out.push(all.docs.map(d => d.id).sort());
      try { await db.collection("tasks").where("n", "~", 1).get(); } catch (e) { out.push(e.code); }
      return out;`);
    expect(r).toEqual([false, { title: "Ship", n: 1 }, { title: "Ship", n: 2, done: true }, [false, true], [["q5", 5]], ["q2", "q4"], "invalid_argument"]);
});

test("a viewer's data/users/<id>/ documents are invisible to another viewer", async ({ browser }) => {
  const { d: h, origin } = await hostedDaemon();
  try {
    const { artifact } = await publishWith(h.base, h.token, "Private", PROBE, { db: {} }, CONTRACT);
    const pa = await ownerOf(browser, origin);
    const fa = await openAt(pa, origin, artifact.id, 1);
    // B is another person, who may read the page and write its data: every
    // browser of the owner's is one viewer.
    const pb = await memberOf(browser, pa, origin, "Bea", rightsOn(artifact.id));
    const fb = await openAt(pb, origin, artifact.id, 1);
    const [ida, idb] = [await publicId(pa), await publicId(pb)];
    expect(ida).not.toBe(idb);
    await withDb(fa, `await db.doc("data/users/" + arg + "/profile").set({ pick: 3 });`, ida);
    expect(await withDb(fa, `return (await db.doc("data/users/" + arg + "/profile").get()).data();`, ida)).toEqual({ pick: 3 });
    const seenByB = await withDb<unknown>(fb, `
      const out = [];
      out.push((await db.doc("data/users/" + arg.a + "/profile").get()).exists);
      out.push((await db.collection("data/users/" + arg.a).get()).size);
      try { await db.doc("data/users/" + arg.a + "/profile").set({ pick: 9 }); out.push("wrote"); } catch (e) { out.push(e.code); }
      await db.doc("data/users/" + arg.b + "/profile").set({ pick: 5 });
      out.push((await db.doc("data/users/" + arg.b + "/profile").get()).data());
      return out;`, { a: ida, b: idb });
    expect(seenByB).toEqual([false, 0, "invalid_argument", { pick: 5 }]);
    expect(await withDb(fa, `return (await db.doc("data/users/" + arg + "/profile").get()).data();`, ida)).toEqual({ pick: 3 });
    await pa.context().close();
    await pb.context().close();
  } finally {
    await h.stop();
  }
});

test("db is unavailable to a page that does not declare it, and its calls reject not_granted", async ({ page }) => {
  const { artifact } = await publishWith(d.base, d.token, "Undeclared", PROBE, {}, CONTRACT);
  const f = await openArtifact(page, d.base, artifact.id, 1);
  expect(await f.evaluate(async () => {
    const db = (window as unknown as { clax: { db: Db & { doc(p: string): { get(): Promise<unknown> } } } }).clax.db;
    const err = await db.doc("tasks/t1").get().then(() => null, (e: { name: string; code: string; retryable: boolean }) => ({ name: e.name, code: e.code, retryable: e.retryable }));
    return { available: await db.available, err };
  })).toEqual({ available: false, err: { name: "HostError", code: "not_granted", retryable: false } });
});

