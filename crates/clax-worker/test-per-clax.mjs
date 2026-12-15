// Each clax's own site server (CLAX_PER_CLAX, src/clax.rs) under
// `wrangler dev --local` as a hosted Clax (HOSTED=1, `http://localhost:<port>`
// its public origin, `localhost` its site domain), over HTTP as a browser
// makes the requests. Run twice, with CLAX_PER_CLAX "1" and then "0", it
// checks that
//
// 1. a signed-in person's frame handshake (`/_clax/session/start` on the
//    site host, the shell's `POST /api/artifacts/<id>/site-code`, the
//    code's redemption) signs them in, and the page and its version files
//    are served;
// 2. with "1", those site requests are answered by the artifact's own
//    object and not the instance's (the test mode's `x-clax-served-by`),
//    a second artifact's by an object of its own (`x-clax-object`); with
//    "0", every one by the instance;
// 3. removing the share refuses the next site request, and leaves the
//    person's site of another artifact served;
// 4. turning the link off refuses a link viewer's next site request (a
//    code `/site-signin` made at the top level);
// 5. wrangler restarts on the same state, and signing out refuses the next
//    site request: the instance kept who it admitted;
// 6. a site opened to the world answers a visitor no one admitted, from
//    its own object with "1";
// 7. with "1", the pass over every artifact completes, and requests to
//    well-formed site hosts of artifacts that do not exist are answered
//    404 by their objects at once: the instance takes no request for them
//    and the objects build no server and keep no table
//    (`GET /_worker/requests`, `GET /_worker/clax-storage`), and no
//    artifact's object keeps the owner's token anywhere in its storage.
//
// Requests go to wrangler's 127.0.0.1 with the `Host` set explicitly
// (node:http), as test-feedback.mjs sends them. Prints one line per check
// and a JSON summary; exits non-zero on the first failure.
// `node test-per-clax.mjs --no-build` skips the build.

import { mkdirSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { STATE, build, freePort, pruneRuns, start, until, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "per-clax-test");
const TOKEN = "per-clax-test-token-" + Math.random().toString(36).slice(2) + Math.random().toString(36).slice(2);
const SECRET = "per-clax setup secret " + Math.random().toString(36).slice(2);

const summary = { ok: false, checks: 0 };

function check(ok, what, detail) {
  summary.checks++;
  if (!ok) throw new Error(`FAIL ${what}: ${JSON.stringify(detail)}`);
  console.log(`ok   ${what}`);
}

/** One request to wrangler on `port`, with exactly `headers` (`Host`
 * included): its status, headers, and the body's text and JSON. */
function send(port, method, path, headers, body) {
  return new Promise((ok, fail) => {
    const req = request({ host: "127.0.0.1", port, method, path, headers, setHost: false }, (res) => {
      const chunks = [];
      res.on("data", (c) => chunks.push(c));
      res.on("end", () => {
        const text = Buffer.concat(chunks).toString("utf8");
        let json = null;
        try {
          json = text ? JSON.parse(text) : null;
        } catch {
          // not JSON
        }
        ok({ status: res.statusCode, headers: res.headers, text, json });
      });
      res.on("error", fail);
    });
    req.on("error", fail);
    if (body !== undefined) req.write(body);
    req.end();
  });
}

/** The value of cookie `name` a response sets, or "". */
function setCookie(res, name) {
  for (const c of res.headers["set-cookie"] ?? []) {
    const [pair] = c.split(";");
    const at = pair.indexOf("=");
    if (pair.slice(0, at) === name) return pair.slice(at + 1);
  }
  return "";
}

/** One run with CLAX_PER_CLAX `perClax`, on fresh state. */
async function run(perClax) {
  const mode = perClax ? "per clax" : "instance";
  const want = perClax ? "clax" : "instance";
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}-${perClax ? 1 : 0}`);
  mkdirSync(dir, { recursive: true });
  const port = await freePort();
  const host = `localhost:${port}`;
  const origin = `http://${host}`;
  const vars = {
    HOSTED: "1",
    PUBLIC_ORIGIN: origin,
    SITE_DOMAIN: "localhost",
    SETUP_SECRET: SECRET,
    CLAX_TOKEN: TOKEN,
    CLAX_TEST_ROUTES: "1",
    CLAX_PER_CLAX: perClax ? "1" : "0",
    CLAX_PER_CLAX_BACKFILLED: perClax ? "1" : "0",
  };
  const config = writeConfig(dir, vars);
  let w = await start(dir, config, perClax ? 1 : 2, port);
  try {
    const owner = (method, path, body) =>
      send(port, method, path, { host, authorization: `Bearer ${TOKEN}`, "content-type": "application/json" }, body === undefined ? undefined : JSON.stringify(body));
    /** A request of the shell's own page with session `cookie`. */
    const shell = (cookie, method, path, body) =>
      send(
        port,
        method,
        path,
        { host, origin, "sec-fetch-site": "same-origin", "content-type": "application/json", ...(cookie ? { cookie: `clax_session=${cookie}` } : {}) },
        body === undefined ? undefined : JSON.stringify(body),
      );
    const siteHost = (aid) => `${aid}.localhost:${port}`;
    /** A subresource GET on `aid`'s site host with site cookie `site`. */
    const onSite = (aid, path, site) => send(port, "GET", path, { host: siteHost(aid), ...(site ? { cookie: `clax_site=${site}` } : {}) });
    /** Redeems `src` on `aid`'s site host beside state `state`: the site cookie, or "". */
    const redeem = async (aid, src, state) => {
      const path = src.slice(src.indexOf("/_clax/session"));
      const r = await send(port, "GET", path, { host: siteHost(aid), cookie: `clax_site_state=${state}` });
      return { r, site: setCookie(r, "clax_site") };
    };

    // The owner, two artifacts, and Sam with each shared.
    const setup = await shell(null, "POST", "/api/hosted/setup", { secret: SECRET, name: "Ada" });
    const ada = setCookie(setup, "clax_session");
    check(setup.status < 300 && ada, `${mode}: the owner sets up and holds a session`, { status: setup.status, text: setup.text.slice(0, 300) });
    const publish = async (title) => {
      const r = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title, files: { "index.html": { content: `<h1>${title}</h1>`, encoding: "utf8" } } });
      check(r.status === 201, `${mode}: ${title} is published`, r.text.slice(0, 300));
      return r.json.artifact.id;
    };
    const a = await publish("Harbour log");
    const b = await publish("Tide tables");
    const invite = await shell(ada, "POST", "/api/people/invites", { name: "Sam" });
    const code = String(invite.json?.invite?.command ?? "").split("/").pop();
    check(invite.status === 201 && code, `${mode}: the owner invites Sam`, invite.text.slice(0, 300));
    const joined = await shell(null, "POST", `/api/hosted/invites/${code}/accept`, {});
    const sam = setCookie(joined, "clax_session");
    check(joined.status === 200 && sam, `${mode}: Sam joins and holds a session`, { status: joined.status, text: joined.text.slice(0, 300) });
    const me = await shell(sam, "GET", "/api/hosted/me");
    const samPid = me.json?.person?.public_id;
    const share = async (aid) => {
      const r = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/shares`, { person: samPid, access: "viewer" });
      check(r.status === 200 && r.json?.share?.id, `${mode}: the owner shares ${aid} with Sam`, r.text.slice(0, 300));
      return r.json.share.id;
    };
    const shareA = await share(a);
    await share(b);

    // 1, 2. The frame handshake, and the page and its version files.
    const frame = async (aid) => {
      const started = await send(port, "GET", "/_clax/session/start?next=%2F", { host: siteHost(aid) });
      const state = setCookie(started, "clax_site_state");
      check(started.status === 200 && state, `${mode}: ${aid}'s frame starts its handshake on the site host`, { status: started.status, text: started.text.slice(0, 200) });
      check(started.headers["x-clax-served-by"] === want, `${mode}: the handshake's start is answered by the ${want}`, started.headers["x-clax-served-by"]);
      const minted = await shell(sam, "POST", `/api/artifacts/${aid}/site-code`, { next: "/", partitioned: true, state });
      check(minted.status === 200 && minted.json?.src, `${mode}: the shell mints Sam's code for ${aid}`, { status: minted.status, text: minted.text.slice(0, 300) });
      const { r, site } = await redeem(aid, minted.json.src, state);
      check(r.status === 302 && site, `${mode}: the code redeems on ${aid}'s site host`, { status: r.status, cookies: r.headers["set-cookie"] });
      check(r.headers["x-clax-served-by"] === want, `${mode}: and by the ${want}`, r.headers["x-clax-served-by"]);
      return site;
    };
    const served = async (aid, site, title) => {
      const objects = new Set();
      for (const path of ["/", "/_clax/v/1/"]) {
        const r = await onSite(aid, path, site);
        check(r.status === 200 && r.text.includes(title), `${mode}: ${aid}'s ${path} is served`, { status: r.status, text: r.text.slice(0, 200) });
        check(r.headers["x-clax-served-by"] === want, `${mode}: ${aid}'s ${path} is answered by the ${want}`, r.headers["x-clax-served-by"]);
        objects.add(r.headers["x-clax-object"]);
      }
      check(objects.size === 1, `${mode}: one object answers ${aid}'s site`, [...objects]);
      return [...objects][0];
    };
    const samA = await frame(a);
    const objA = await served(a, samA, "Harbour log");
    const samB = await frame(b);
    const objB = await served(b, samB, "Tide tables");
    const app = await owner("GET", "/api/artifacts");
    check(app.headers["x-clax-served-by"] === "instance", `${mode}: the app host is the instance's`, app.headers["x-clax-served-by"]);
    if (perClax) {
      check(objA !== objB && objA !== app.headers["x-clax-object"] && objB !== app.headers["x-clax-object"], "per clax: each artifact's site has an object of its own, not the instance's", { objA, objB, instance: app.headers["x-clax-object"] });
    } else {
      check(objA === objB && objA === app.headers["x-clax-object"], "instance: every site is the instance's object", { objA, objB, instance: app.headers["x-clax-object"] });
    }

    // 3. Removing the share refuses the next request; the other site stays.
    const removed = await shell(ada, "DELETE", `/api/hosted/artifacts/${a}/shares/${shareA}`);
    check(removed.status === 200, `${mode}: the owner removes Sam's share of ${a}`, removed.text.slice(0, 300));
    const after = await onSite(a, "/", samA);
    check(after.status === 401, `${mode}: the next site request after the share's removal is refused`, { status: after.status, text: after.text.slice(0, 200) });
    const other = await onSite(b, "/", samB);
    check(other.status === 200, `${mode}: Sam's site of the other artifact is still served`, { status: other.status, text: other.text.slice(0, 200) });

    // 4. A link viewer's code from the top level; the link turned off.
    const link = await shell(ada, "PUT", `/api/hosted/artifacts/${a}/link`, { access: "viewer" });
    check(link.status === 200, `${mode}: the owner shares ${a} by link`, link.text.slice(0, 300));
    const state = "per-clax-link-state";
    const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(a))}&next=%2F&state=${state}`, { host });
    check(signin.status === 302 && signin.headers.location?.includes("/_clax/session?"), `${mode}: /site-signin makes a link viewer's code`, { status: signin.status, location: signin.headers.location });
    const viewer = (await redeem(a, signin.headers.location, state)).site;
    const read = await onSite(a, "/", viewer);
    check(read.status === 200 && read.headers["x-clax-served-by"] === want, `${mode}: the link viewer reads ${a}'s site from the ${want}`, { status: read.status, by: read.headers["x-clax-served-by"] });
    const off = await shell(ada, "PUT", `/api/hosted/artifacts/${a}/link`, { access: null });
    check(off.status === 200, `${mode}: the owner turns the link off`, off.text.slice(0, 300));
    const gone = await onSite(a, "/", viewer);
    check(gone.status === 401, `${mode}: the next site request after the link is off is refused`, { status: gone.status, text: gone.text.slice(0, 200) });

    // 5. A restart, then signing out.
    await w.stop();
    w = await start(dir, config, perClax ? 3 : 4, port);
    const still = await onSite(b, "/", samB);
    check(still.status === 200, `${mode}: after a restart Sam's site of ${b} is served`, { status: still.status, text: still.text.slice(0, 200) });
    const out = await shell(sam, "POST", "/api/hosted/signout", {});
    check(out.status < 300, `${mode}: Sam signs out`, { status: out.status, text: out.text.slice(0, 300) });
    const signedOut = await onSite(b, "/", samB);
    check(signedOut.status === 401, `${mode}: the next site request after signing out is refused`, { status: signedOut.status, text: signedOut.text.slice(0, 200) });

    // 6. A site open to the world, read by a visitor nobody admitted.
    const open = await publish("Open log");
    const opened = await owner("PATCH", `/api/artifacts/${open}`, { site_access: "world" });
    check(opened.status === 200, `${mode}: the owner opens ${open}'s site to the world`, opened.text.slice(0, 300));
    const visitor = await onSite(open, "/", null);
    check(visitor.status === 200 && visitor.text.includes("Open log"), `${mode}: a visitor nobody admitted reads ${open}'s site`, { status: visitor.status, text: visitor.text.slice(0, 200) });
    check(visitor.headers["x-clax-served-by"] === want, `${mode}: the visitor is answered by the ${want}`, visitor.headers["x-clax-served-by"]);

    if (perClax) {
      // 7. Every artifact was sent its copy; missing artifacts' sites cost
      // the instance nothing.
      const counted = () => owner("GET", "/_worker/requests").then((r) => r.json);
      const done = await until("the pass over every artifact completes", async () => {
        const c = await counted();
        return c?.site_copies?.complete_at && !c.site_copies.passing && c;
      });
      check(done.site_copies.per_clax === true, "per clax: the instance sends the copies", done.site_copies);
      const before = (await counted()).requests;
      const letters = "abcdefghjkmnpqrstvwxyz23456789";
      const ids = [];
      for (let i = 0; i < 5; i++) {
        let id = "";
        for (let j = 0; j < 12; j++) id += letters[Math.floor(Math.random() * letters.length)];
        ids.push(id);
      }
      for (const id of ids) {
        const r = await onSite(id, "/", null);
        check(r.status === 404 && r.headers["x-clax-served-by"] === "clax", `per clax: ${id}, which no artifact has, is 404 from its own object`, { status: r.status, by: r.headers["x-clax-served-by"], text: r.text.slice(0, 200) });
        const health = await onSite(id, "/_clax/healthz", null);
        check(health.status === 200, `per clax: ${id}'s health answers without a copy`, health.status);
      }
      const after = (await counted()).requests;
      check(after === before, "per clax: the instance took no request for them", { before, after });
      for (const id of ids) {
        const kept = (await onSite(id, "/_worker/clax-storage", null)).json;
        check(kept && kept.built === false && kept.tables.length === 0, `per clax: ${id}'s object built no server and keeps no table`, kept);
      }
      // No object holds the owner's token.
      for (const aid of [a, b, open]) {
        const kept = (await onSite(aid, `/_worker/clax-storage?needle=${encodeURIComponent(TOKEN)}`, null)).json;
        check(kept && kept.built === true && kept.tables.length > 0, `per clax: ${aid}'s object holds its copy`, kept);
        check(kept.holds === false, `per clax: ${aid}'s object keeps nothing that holds the owner's token`, kept);
      }
    }
  } finally {
    await w.stop();
  }
}

async function main() {
  await build();
  pruneRuns(ROOT, 4);
  let stopping = false;
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => (stopping = true));
  for (const perClax of [true, false]) {
    if (stopping) break;
    await run(perClax);
  }
  summary.ok = true;
}

try {
  await main();
} finally {
  console.log(JSON.stringify(summary));
}
