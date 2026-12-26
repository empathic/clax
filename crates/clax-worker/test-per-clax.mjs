// Each clax's own site server (src/clax.rs) under `wrangler dev --local`
// as a hosted Clax (HOSTED=1, `http://localhost:<port>` its public origin,
// `localhost` its site domain), over HTTP as a browser makes the requests.
// It checks that
//
// 1. a signed-in person's frame handshake (`/_clax/session/start` on the
//    site host, the shell's `POST /api/artifacts/<id>/site-code`, the
//    code's redemption) signs them in, and the page and its version files
//    are served;
// 2. those site requests are answered by the artifact's own object and not
//    the instance's (the test mode's `x-clax-served-by`), a second
//    artifact's by an object of its own (`x-clax-object`);
// 3. removing the share refuses the next site request, and leaves the
//    person's site of another artifact served;
// 4. turning the link off refuses a link viewer's next site request (a
//    code `/site-signin` made at the top level);
// 5. wrangler restarts on the same state, and signing out refuses the next
//    site request: the instance kept who it admitted;
// 6. a site opened to the world answers a visitor no one admitted, from
//    its own object;
//    The owner's token there is answered as the instance answered it
//    (a site session still needed, a world site served), another token
//    is the gate's 401;
// 7. the site host is complete: a page's document write on its site
//    reaches the owner's stream on the app host (a `doc` event on
//    `docs:<ID>`) and the instance's audit history; a page view reported
//    on the site is counted in the instance's totals; an asset a page
//    uploads is the instance's and listed on the site at once, and its
//    deletion likewise; an agent's draft is served on the site; the app
//    host's room and the site's are one hub in the artifact's object (an
//    app host socket hears a site socket's peer, and the reverse), the app
//    host's caller decided by the instance once per socket, a foreign
//    origin refused as the instance refused it; and of all those site
//    requests only the asset writes, the draft's file and the page's read
//    of its artifact (answered as the instance answers it) reach the
//    instance as requests (`from_claxen` of
//    `GET /_worker/requests`), the document write as one call telling it
//    the change, the view as one batch from the clax's alarm, and nothing
//    else;
//    each object keeps the number of the last copy it took in its own
//    storage, as its store recorded it (checked under 9);
// 8. before every artifact has its copy (the pass held), an artifact whose
//    object holds none is served from it once it asked the instance, in
//    one call however many requests came at once; the sites of IDs no
//    artifact has answer as the instance answered them (a private site's
//    refusal: 401 `site_session_required`, a navigation sent to sign in),
//    one call each and none for their repeats, a caller's own
//    `x-clax-sync-complete` aside, and their objects keep no table;
// 9. once the pass completes, such sites cost the instance at most one
//    call per Worker isolate, then none: after another restart, one
//    question of the new isolate's and no call from any object; and no
//    artifact's object keeps the owner's token anywhere in its storage;
// 10. an app host room socket of a session that minted no site code for its
//     page closes (4403) when that session signs out;
// 11. while a hosted session holds an app host room socket on an artifact
//     (so each copy its object takes in checks that session again with the
//     instance), two changes to it at once, a publish and the link turned
//     off, both reach its object: the new version is served there, a link
//     viewer is refused, the socket stays open, and a third request for
//     the artifact is answered;
// 12. a publish and the link turned off sent at once for one artifact,
//     round after round: once the link-off is answered, whatever the
//     publish's own request is doing, the link viewer's next site request
//     is refused.
// 13. an artifact's live sockets on the app host are held by its shell
//     object (src/shell.rs): two people's sockets are welcomed, the
//     instance asked once per socket who its caller is
//     (`from_shells.live`); what one's pointer sends reaches the other
//     with no request to the instance and no message on a socket of its
//     own; an object that lost what its
//     sockets carried (the test route's forget, as a wake from
//     hibernation) asks the instance once for all of them and welcomes
//     each again; a socket that closes gives its seat back in one call; a
//     foreign origin, and the owner's agent, are refused as the instance
//     refuses them; a request of
//     that path that is no upgrade is the instance's; and deleting the
//     artifact closes its sockets 4410.
// 14. a feedback long-poll that mirrors (`mirror=true`), waiting in one
//     request of the instance's, is answered by another request that starts
//     a thread sent to no agent: `changed` names the artifact and nothing
//     else; an agent's own poll waiting beside it ends with nothing.
//
// Requests go to wrangler's 127.0.0.1 with the `Host` set explicitly
// (node:http), as test-feedback.mjs sends them. Prints one line per check
// and a JSON summary; exits non-zero on the first failure.
// `node test-per-clax.mjs --no-build` skips the build.

import { mkdirSync } from "node:fs";
import { request } from "node:http";
import { join } from "node:path";
import { HANG_MS, STATE, build, freePort, pruneRuns, start, timeout, until, writeConfig } from "./harness.mjs";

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

/** One run, on fresh state. */
async function run() {
  const mode = "per clax";
  const want = "artifact";
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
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
    // A batch of page views is due 1 ms after its first view.
    CLAX_TEST_ANALYTICS_BATCH_MS: "1",
  };
  // Until the restart (5) the pass over every artifact is held where it
  // is: not every artifact has its copy.
  const held = writeConfig(dir, { ...vars, CLAX_TEST_PASS_BATCH: "0" }, "wrangler-held.json");
  const config = writeConfig(dir, vars);
  let w = await start(dir, held, 1, port);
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
    /** A subresource GET on `aid`'s site host with site cookie `site`
     * and `extra` headers. */
    const onSite = (aid, path, site, extra = {}) => send(port, "GET", path, { host: siteHost(aid), ...extra, ...(site ? { cookie: `clax_site=${site}` } : {}) });
    const counted = () => owner("GET", "/_worker/requests").then((r) => r.json);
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
    check(objA !== objB && objA !== app.headers["x-clax-object"] && objB !== app.headers["x-clax-object"], "per clax: each artifact's site has an object of its own, not the instance's", { objA, objB, instance: app.headers["x-clax-object"] });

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

    // 8. Before every artifact has its copy: a clax's object with none asks
    // for it once, and answers as for an artifact that does not exist when
    // there is none.
    await beforeEveryCopy({ mode, want, port, owner, onSite, counted, publish, a });

    // 5. A restart, then signing out.
    await w.stop();
    w = await start(dir, config, 2, port);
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

    // The owner's token on a site host is answered as the instance's site
    // host answered it: no site session (401 `site_session_required`) on a
    // private site, a site open to the world served, a site of no artifact
    // refused alike; another token is the gate's 401.
    const bearer = { authorization: `Bearer ${TOKEN}` };
    const ownersPrivate = await onSite(a, "/", null, bearer);
    check(refusedAsMissing(ownersPrivate), `${mode}: the owner's token on a private site host still needs a site session`, { status: ownersPrivate.status, text: ownersPrivate.text.slice(0, 200) });
    const ownersOpen = await onSite(open, "/", null, bearer);
    check(ownersOpen.status === 200 && ownersOpen.text.includes("Open log"), `${mode}: the owner's token on a site open to the world is served`, { status: ownersOpen.status, text: ownersOpen.text.slice(0, 200) });
    const ownersMissing = await onSite(missing(1)[0], "/", null, bearer);
    check(refusedAsMissing(ownersMissing), `${mode}: the owner's token on a site of no artifact still needs a site session`, { status: ownersMissing.status, text: ownersMissing.text.slice(0, 200) });
    const otherToken = await onSite(open, "/", null, { authorization: "Bearer not-the-owners-token-0123456789abcdef" });
    check(otherToken.status === 401 && otherToken.json?.error?.code === "unauthorized", `${mode}: another token on a site host is the gate's 401`, { status: otherToken.status, text: otherToken.text.slice(0, 200) });

    // 7. The site host is complete.
    await complete({ mode, want, port, host, origin, owner, shell, ada, siteHost, redeem, counted });

    {
      // 9. Every artifact was sent its copy: missing artifacts' sites cost
      // the instance nothing once the Worker knows it.
      await until("the pass over every artifact completes", async () => {
        const c = await counted();
        return c?.site_copies?.complete_at && !c.site_copies.passing && c;
      });
      // This isolate asked where the copies stood once, at its first site
      // request, most likely before the pass completed: then the first
      // object that asks for a copy now hears it, and so does the Worker.
      const asked = (await counted()).site_copies_asked;
      check(asked === 1, "per clax: the Worker asked the instance once since the restart", asked);
      const first = missing(1)[0];
      let before = await counted();
      const r = await onSite(first, "/", null);
      check(refusedAsMissing(r), `per clax: ${first}, which no artifact has, is answered as the instance answers a site it does not hold`, { status: r.status, text: r.text.slice(0, 200) });
      let after = await counted();
      const pulls = after.from_claxen.pulls - before.from_claxen.pulls;
      check(pulls <= 1 && after.requests - before.requests === pulls, "per clax: at most one call, which tells the Worker every artifact has its copy", { before, after });
      const ids = missing(5);
      before = await counted();
      for (const id of ids) {
        const r = await onSite(id, "/", null);
        check(refusedAsMissing(r) && r.headers["x-clax-served-by"] === want, `per clax: ${id}, which no artifact has, is answered by its own object at once`, { status: r.status, by: r.headers["x-clax-served-by"], text: r.text.slice(0, 200) });
        check(r.headers["x-clax-sync-complete"] === undefined, `per clax: the Worker keeps its header to itself`, r.headers);
        const health = await onSite(id, "/_clax/healthz", null);
        check(health.status === 200, `per clax: ${id}'s health answers without a copy`, health.status);
      }
      after = await counted();
      check(after.requests === before.requests, "per clax: the instance took no request for them", { before, after });
      // A Worker isolate new since every artifact has its copy asks once,
      // and no object asks at all.
      await w.stop();
      w = await start(dir, config, 3, port);
      const fresh = missing(5);
      const health = await onSite(fresh[0], "/_clax/healthz", null);
      check(health.status === 200, "per clax: a site's health answers after another restart", health.status);
      before = await counted();
      check(before.site_copies_asked === 1, "per clax: the new isolate asked the instance once", before);
      for (const id of fresh) {
        const r = await onSite(id, "/", null);
        check(refusedAsMissing(r), `per clax: ${id} is answered as a site the instance does not hold`, { status: r.status, text: r.text.slice(0, 200) });
        const again = await onSite(id, "/", null, { "x-clax-sync-complete": "1" });
        check(refusedAsMissing(again), `per clax: ${id} again, a header of the caller's own aside`, again.status);
      }
      after = await counted();
      check(after.requests === before.requests && after.site_copies_asked === 1, "per clax: after every artifact has its copy, missing sites cost the instance no call", { before, after });
      for (const id of [...ids, ...fresh]) {
        const kept = (await onSite(id, "/_worker/clax-storage", null)).json;
        check(kept && kept.built === false && kept.tables.length === 0, `per clax: ${id}'s object built no server over its storage and keeps no table`, kept);
      }
      // No object holds the owner's token.
      for (const aid of [a, b, open]) {
        const kept = (await onSite(aid, `/_worker/clax-storage?needle=${encodeURIComponent(TOKEN)}`, null)).json;
        check(kept && kept.built === true && kept.tables.length > 0, `per clax: ${aid}'s object holds its copy`, kept);
        check(kept.holds === false, `per clax: ${aid}'s object keeps nothing that holds the owner's token`, kept);
        // The last copy it took is kept in its storage too, to be read
        // with no server: the number its store recorded.
        check(kept.copy_stored > 0 && kept.copy_taken === kept.copy_stored, `per clax: ${aid}'s object keeps the number of the last copy it took in its storage`, kept);
      }
    }

    // 11. Two changes at once to an artifact a hosted session's room
    // socket is open on.
    await racingChanges({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, onSite });

    // 12. A publish and the link turned off at once, many times.
    await linkOffWhilePublishing({ mode, port, owner, shell, ada, siteHost, redeem, onSite });

    // 10. An app host room socket of a session that minted no site code.
    // 13. The live sockets, before 10 ends the owner's session.
    await liveSockets({ mode, port, host, origin, owner, shell, ada, counted });
    // 14. A mirroring feedback poll, woken by another request.
    await mirrorWoken({ mode, port, host, origin, owner, ada });
    await unmintedRoom({ mode, port, host, origin, owner, shell, ada });
  } finally {
    await w.stop();
  }
}

/** `n` well-formed artifact IDs that no artifact has. */
function missing(n) {
  const letters = "abcdefghjkmnpqrstvwxyz23456789";
  const ids = [];
  for (let i = 0; i < n; i++) {
    let id = "";
    for (let j = 0; j < 12; j++) id += letters[Math.floor(Math.random() * letters.length)];
    ids.push(id);
  }
  return ids;
}

/** Whether `r`, a subresource GET with no site session, is what the
 * instance answered for a site it does not hold (or one closed to the
 * caller): 401 `site_session_required`. */
function refusedAsMissing(r) {
  return r.status === 401 && r.json?.error?.code === "site_session_required";
}

/** Check 8 (see the top), while the pass over every artifact is held:
 * an artifact whose object holds no copy is served once that object asked
 * the instance for it, in one call however many requests came at once;
 * the sites of IDs no artifact has answer as the instance answered them
 * (the same as a private site's to a caller without a session), one call
 * each, the refusal remembered, a caller's own `x-clax-sync-complete`
 * aside; and their objects keep nothing. */
async function beforeEveryCopy({ mode, want, port, owner, onSite, counted, publish, a }) {
  const c0 = await counted();
  check(!c0.site_copies.complete_at && c0.site_copies.passing, `${mode}: the pass is held, and not every artifact has its copy`, c0.site_copies);
  check(c0.site_copies_asked === 1, `${mode}: the Worker asked where the copies stand once`, c0);
  const pulled = await publish("Pulled log");
  const opened = await owner("PATCH", `/api/artifacts/${pulled}`, { site_access: "world" });
  check(opened.status === 200, `${mode}: the owner opens ${pulled}'s site to the world`, opened.text.slice(0, 300));
  const forgot = await send(port, "POST", "/_worker/clax-forget", { host: `${pulled}.localhost:${port}` });
  check(forgot.status === 200, `${mode}: ${pulled}'s object forgets its copy, as one made before any was sent`, forgot.text);
  let before = await counted();
  const three = await Promise.all([1, 2, 3].map(() => onSite(pulled, "/", null)));
  for (const r of three) {
    check(r.status === 200 && r.text.includes("Pulled log") && r.headers["x-clax-served-by"] === want, `${mode}: a visitor reads ${pulled}'s site from its object, which held no copy`, { status: r.status, by: r.headers["x-clax-served-by"], text: r.text.slice(0, 200) });
  }
  let after = await counted();
  check(after.from_claxen.pulls - before.from_claxen.pulls === 1, `${mode}: three requests at once, one call for the copy`, { before, after });
  check(after.requests - before.requests === 1, `${mode}: and no other request reached the instance`, { before, after });
  // What the instance answers for a private site to a caller without a
  // session, and what a site of an ID no artifact has answers.
  const priv = await onSite(a, "/", null);
  check(refusedAsMissing(priv), `${mode}: a private site refuses a caller without a session`, { status: priv.status, text: priv.text.slice(0, 200) });
  const nav = { accept: "text/html", "sec-fetch-mode": "navigate", "sec-fetch-dest": "document" };
  const privNav = await onSite(a, "/", null, nav);
  const ids = missing(5);
  before = await counted();
  for (const id of ids) {
    const spoofed = await onSite(id, "/", null, { "x-clax-sync-complete": "1" });
    check(refusedAsMissing(spoofed), `${mode}: ${id}, which no artifact has, answers as a private site does`, { status: spoofed.status, text: spoofed.text.slice(0, 200) });
    const again = await onSite(id, "/_clax/v/1/", null);
    check(refusedAsMissing(again), `${mode}: and again`, { status: again.status, text: again.text.slice(0, 200) });
    const navigated = await onSite(id, "/", null, nav);
    check(navigated.status === privNav.status && (navigated.headers.location ?? "").split("?")[0] === (privNav.headers.location ?? "").split("?")[0], `${mode}: a navigation to it is sent to sign in, as one to a private site is`, { status: navigated.status, location: navigated.headers.location, private: { status: privNav.status, location: privNav.headers.location } });
  }
  after = await counted();
  check(after.from_claxen.pulls - before.from_claxen.pulls === 5 && after.requests - before.requests === 5, `${mode}: one call for each, the caller's own header aside, and none for its repeats`, { before, after });
  for (const id of ids) {
    const kept = (await onSite(id, "/_worker/clax-storage", null)).json;
    check(kept && kept.built === false && kept.tables.length === 0, `${mode}: ${id}'s object built no server over its storage and keeps no table`, kept);
  }
}

/** The owner's stream on the app host, subscribed to `topics`: the
 * events it has carried (`{name, data}`), and `close`. */
async function streamOf(port, host, origin, cookie, topics) {
  // The app host by name (its `Host` is the instance's public origin's);
  // the browser's cookie and origin as the shell sends them.
  const ws = new WebSocket(`ws://${host}/api/stream`, { headers: { origin, cookie: `clax_session=${cookie}` } });
  const events = [];
  let id = null;
  let ended = null;
  ws.onclose = (e) => (ended = { code: e.code, reason: e.reason });
  ws.onerror = (e) => (ended = { error: String(e.message ?? e.type) });
  ws.onmessage = (e) => {
    const text = String(e.data);
    const name = /^event: (.*)$/m.exec(text)?.[1];
    const data = /^data: (.*)$/m.exec(text)?.[1];
    if (!name || !data) return;
    const parsed = JSON.parse(data);
    if (name === "ready") id = parsed.stream;
    events.push({ name, data: parsed });
  };
  await until("the owner's stream is ready", async () => {
    if (ended) throw new Error(`the owner's stream ended: ${JSON.stringify(ended)}`);
    return id;
  });
  const r = await send(port, "POST", `/api/stream/${id}`, { host, origin, "sec-fetch-site": "same-origin", "content-type": "application/json", cookie: `clax_session=${cookie}` }, JSON.stringify({ subscribe: topics, unsubscribe: [] }));
  if (r.status !== 200) throw new Error(`the stream did not subscribe: ${r.status} ${r.text}`);
  return { events, close: () => ws.close() };
}

/** A multipart body of one `file` field. */
function multipart(name, type, content) {
  const boundary = "per-clax-" + Math.random().toString(36).slice(2);
  const body = Buffer.from(`--${boundary}\r\nContent-Disposition: form-data; name="file"; filename="${name}"\r\nContent-Type: ${type}\r\n\r\n${content}\r\n--${boundary}--\r\n`);
  return { type: `multipart/form-data; boundary=${boundary}`, body };
}

/** Check 7 (see the top): the site host is complete. */
/** A room socket: the frames it has carried (each parsed), its close,
 * and `close`. */
function roomSocket(url, headers) {
  const frames = [];
  let closed = null;
  const ws = new WebSocket(url, { headers });
  ws.onmessage = (e) => {
    try {
      frames.push(JSON.parse(String(e.data)));
    } catch {
      // not JSON
    }
  };
  ws.onclose = (e) => (closed = { code: e.code, reason: e.reason });
  ws.onerror = (e) => (closed ??= { error: String(e.message ?? e.type) });
  return { frames, closed: () => closed, close: () => ws.close(), send: (v) => ws.send(JSON.stringify(v)) };
}

/** Part of check 7: the app host's room and the site's are one hub. */
async function oneRoom({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, counted }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide board", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Tide board</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring room`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const started = await send(port, "GET", "/_clax/session/start?next=%2F", { host: siteHost(aid) });
  const state = setCookie(started, "clax_site_state");
  const minted = await shell(ada, "POST", `/api/artifacts/${aid}/site-code`, { next: "/", partitioned: true, state });
  const mine = (await redeem(aid, minted.json.src, state)).site;
  check(mine, `${mode}: the owner's code redeems on the board's site`, minted.text.slice(0, 200));
  const before = await counted();
  const app = roomSocket(`ws://${host}/api/artifacts/${aid}/room?peer=00000000000000ap`, { origin, cookie: `clax_session=${ada}` });
  const welcomed = await until("the app host's room socket is welcomed", async () => {
    if (app.closed()) throw new Error(`closed: ${JSON.stringify(app.closed())}`);
    return app.frames.find((f) => f.t === "welcome");
  });
  check(welcomed.peer === "00000000000000ap", `${mode}: the app host's room socket opens as before`, welcomed);
  const site = roomSocket(`ws://${siteHost(aid)}/_clax/api/room?peer=0000000000000ste`, { origin: `http://${siteHost(aid)}`, cookie: `clax_site=${mine}` });
  await until("the site's room socket is welcomed", async () => {
    if (site.closed()) throw new Error(`closed: ${JSON.stringify(site.closed())}`);
    return site.frames.find((f) => f.t === "welcome");
  });
  // Each says where it is: a peer's presence reaches every other peer.
  site.send({ t: "presence", room: null, state: { at: "site" } });
  app.send({ t: "presence", room: null, state: { at: "app" } });
  await until("the app host's socket hears the site's peer", async () => app.frames.some((f) => JSON.stringify(f).includes("0000000000000ste")));
  await until("the site's socket hears the app host's peer", async () => site.frames.some((f) => JSON.stringify(f).includes("00000000000000ap")));
  check(true, `${mode}: the app host's room socket and the site's share one hub`);
  const after = await counted();
  check(after.from_claxen.rooms - before.from_claxen.rooms === 1, `${mode}: the instance decided the app host's caller once`, { before: before.from_claxen, after: after.from_claxen });
  app.close();
  site.close();
  // A foreign origin is refused before the upgrade, as the instance refused it.
  const foreign = await send(port, "GET", `/api/artifacts/${aid}/room?peer=00000000000000ff`, { host, origin: "http://evil.example", cookie: `clax_session=${ada}`, upgrade: "websocket", connection: "Upgrade", "sec-websocket-version": "13", "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==" });
  check(foreign.status === 403 && foreign.json?.error?.code === "forbidden_origin", `${mode}: a foreign origin's room request is refused 403 forbidden_origin`, { status: foreign.status, text: foreign.text.slice(0, 200) });
}

/** `p`, or a failure naming `what` once the hang guard (HANG_MS) passed:
 * a request that never answers fails the check rather than the run. */
async function answered(what, p) {
  const out = await Promise.race([p, timeout(HANG_MS)]);
  if (out === "timeout") throw new Error(`FAIL ${what}: no answer after ${HANG_MS} ms (hang guard)`);
  return out;
}

/** Check 11 (see the top): two changes at once to an artifact a hosted
 * session's app host room socket is open on. Each copy the artifact's
 * object takes in checks that socket's session again with the instance
 * (`POST /_internal/clax/session-reads`), while the instance's send of
 * that copy awaits the object's answer. */
async function racingChanges({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, onSite }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide race", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Tide race</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring room, to change twice at once`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const link = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: "viewer" });
  check(link.status === 200, `${mode}: the owner shares ${aid} by link`, link.text.slice(0, 300));
  const state = "per-clax-race-state";
  const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(aid))}&next=%2F&state=${state}`, { host });
  const viewer = (await redeem(aid, signin.headers.location ?? "", state)).site;
  check(viewer && (await onSite(aid, "/", viewer)).status === 200, `${mode}: a link viewer reads ${aid}'s site`, { status: signin.status });
  const started = await send(port, "GET", "/_clax/session/start?next=%2F", { host: siteHost(aid) });
  const ownState = setCookie(started, "clax_site_state");
  const minted = await shell(ada, "POST", `/api/artifacts/${aid}/site-code`, { next: "/", partitioned: true, state: ownState });
  const mine = (await redeem(aid, minted.json?.src ?? "", ownState)).site;
  check(mine, `${mode}: the owner's code redeems on ${aid}'s site`, minted.text.slice(0, 200));
  const socket = roomSocket(`ws://${host}/api/artifacts/${aid}/room?peer=00000000000000rc`, { origin, cookie: `clax_session=${ada}` });
  await until("the racing page's app host room socket is welcomed", async () => {
    if (socket.closed()) throw new Error(`closed: ${JSON.stringify(socket.closed())}`);
    return socket.frames.find((f) => f.t === "welcome");
  });
  const [published, off] = await answered(
    "a publish and the link turned off at once",
    Promise.all([
      owner("POST", `/api/artifacts/${aid}/versions`, { if_version: 1, files: { "index.html": { content: "<h1>Tide race, again</h1>", encoding: "utf8" } } }),
      shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: null }),
    ]),
  );
  check(published.status === 201 && off.status === 200, `${mode}: a publish and the link turned off, sent at once, are both answered`, { published: published.status, off: off.status, text: published.text.slice(0, 200) });
  const refused = await answered("the link viewer's next request", onSite(aid, "/", viewer));
  check(refused.status === 401, `${mode}: the link viewer is refused once both are answered`, { status: refused.status, text: refused.text.slice(0, 200) });
  const fresh = await answered("the owner's read of the new version", onSite(aid, "/_clax/v/2/", mine));
  check(fresh.status === 200 && fresh.text.includes("Tide race, again"), `${mode}: the new version is served by ${aid}'s object`, { status: fresh.status, text: fresh.text.slice(0, 200) });
  const third = await answered("a third request for the artifact", owner("PATCH", `/api/artifacts/${aid}`, { title: "Tide race, third" }));
  check(third.status === 200, `${mode}: a third request for ${aid} is answered`, { status: third.status, text: third.text.slice(0, 200) });
  check(!socket.closed(), `${mode}: the owner's room socket on ${aid} stays open`, socket.closed());
  socket.close();
}

/** Check 12 (see the top): a publish and the link turned off sent at once
 * for one artifact, `ROUNDS` times. The link-off's answer is awaited
 * alone and the viewer's next request sent at once, so another request's
 * flush (the publish's) may have taken the link-off off the instance's due
 * list and still be sending it. */
async function linkOffWhilePublishing({ mode, port, owner, shell, ada, siteHost, redeem, onSite }) {
  const ROUNDS = 12;
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Neap", files: { "index.html": { content: "<h1>Neap 1</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page to turn its link off while publishing`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  let refusedEvery = true;
  const seen = [];
  for (let n = 1; n <= ROUNDS; n++) {
    const on = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: "viewer" });
    const state = `per-clax-neap-${n}`;
    const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(aid))}&next=%2F&state=${state}`, { host: `localhost:${port}` });
    const viewer = (await redeem(aid, signin.headers.location ?? "", state)).site;
    const read = viewer ? await onSite(aid, "/", viewer) : { status: 0 };
    if (on.status !== 200 || read.status !== 200) {
      check(false, `${mode}: round ${n}: the link is on and its viewer reads ${aid}'s site`, { on: on.status, signin: signin.status, read: read.status });
    }
    const published = owner("POST", `/api/artifacts/${aid}/versions`, { if_version: n, files: { "index.html": { content: `<h1>Neap ${n + 1}</h1>`, encoding: "utf8" } } });
    const off = await answered(`round ${n}'s link-off`, shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: null }));
    const next = await answered(`round ${n}'s viewer's next request`, onSite(aid, "/", viewer));
    const pub = await answered(`round ${n}'s publish`, published);
    seen.push({ n, off: off.status, next: next.status, publish: pub.status });
    if (off.status !== 200 || pub.status !== 201) {
      check(false, `${mode}: round ${n}: the publish and the link-off are both answered`, { off: off.status, publish: pub.status, text: pub.text.slice(0, 200) });
    }
    refusedEvery &&= next.status === 401;
  }
  check(refusedEvery, `${mode}: ${ROUNDS} times a link turned off while a publish runs refuses the viewer's next site request once its answer is in`, seen);
}

/** Check 13 (see the top): an artifact's live sockets on the app host
 * are its shell object's. */
async function liveSockets({ mode, port, host, origin, owner, shell, ada, counted }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide live", files: { "index.html": { content: "<h1>Tide live</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page to point at together`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  // Kim: Sam signed out under 5.
  const invite = await shell(ada, "POST", "/api/people/invites", { name: "Kim" });
  const code = String(invite.json?.invite?.command ?? "").split("/").pop();
  const joined = await shell(null, "POST", `/api/hosted/invites/${code}/accept`, {});
  const kim = setCookie(joined, "clax_session");
  const kimPid = (await shell(kim, "GET", "/api/hosted/me")).json?.person?.public_id;
  check(joined.status === 200 && kim && kimPid, `${mode}: Kim joins and holds a session`, { status: joined.status, text: joined.text.slice(0, 300) });
  const shared = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/shares`, { person: kimPid, access: "viewer" });
  check(shared.status === 200, `${mode}: the owner shares ${aid} with Kim`, shared.text.slice(0, 300));
  // A page that opens a live socket has its viewer.
  for (const cookie of [ada, kim]) {
    const me = await shell(cookie, "GET", "/api/viewers/me");
    check(me.status === 200, `${mode}: a browser reads its viewer`, { status: me.status, text: me.text.slice(0, 200) });
  }
  const url = `ws://${host}/api/artifacts/${aid}/live`;
  const probe = () => send(port, "GET", `/_worker/clax-shell/${aid}`, { host }).then((r) => r.json);
  const welcomes = (s) => s.frames.filter((f) => f.t === "welcome");
  const welcomed = (what, s, n = 1) =>
    until(what, async () => {
      if (s.closed()) throw new Error(`closed: ${JSON.stringify(s.closed())}`);
      return welcomes(s).length >= n && welcomes(s).at(-1);
    });
  const before = await counted();
  const hers = roomSocket(url, { origin, cookie: `clax_session=${ada}` });
  const his = roomSocket(url, { origin, cookie: `clax_session=${kim}` });
  const herWelcome = await welcomed("the owner's live socket is welcomed", hers);
  const hisWelcome = await welcomed("Kim's live socket is welcomed", his);
  check(hisWelcome.person_id === kimPid && herWelcome.person_id && herWelcome.person_id !== kimPid, `${mode}: each live socket is welcomed as its own person`, { herWelcome, hisWelcome });
  const opened = await counted();
  check(opened.from_shells.live - before.from_shells.live === 2, `${mode}: the instance decided each live socket's caller once`, { before: before.from_shells, after: opened.from_shells });
  const held = await probe();
  check(held?.sockets === 2 && held?.joined === 2, `${mode}: ${aid}'s shell object holds both live sockets`, held);

  // A pointer's move reaches the other person and never the instance.
  for (let n = 0; n < 5; n++) hers.send({ t: "cursor", version: 1, file: "index.html", anchor: { path: [0], offset: n, x: 0.5, y: 0.5 } });
  await until("Kim's socket hears the owner's pointer", async () => his.frames.some((f) => f.t === "live" && JSON.stringify(f).includes(herWelcome.person_id)));
  const pointed = await counted();
  check(
    pointed.requests === opened.requests && pointed.messages === opened.messages,
    `${mode}: what a pointer sends reaches no request of the instance's and no socket of its own`,
    { before: [opened.requests, opened.messages], after: [pointed.requests, pointed.messages] },
  );

  // The object lost what its sockets carried: one call decides both again.
  const forgot = await send(port, "POST", `/_worker/clax-shell/${aid}/forget`, { host });
  const emptied = await probe();
  check(forgot.status === 204 && emptied?.sockets === 2 && emptied?.joined === 0, `${mode}: ${aid}'s shell object forgets what its sockets carried, the sockets kept`, { status: forgot.status, emptied });
  hers.send({ t: "cursor", version: 1, file: "index.html", anchor: { path: [0], offset: 9, x: 0.25, y: 0.25 } });
  await welcomed("the owner's live socket is welcomed again", hers, 2);
  await welcomed("Kim's live socket is welcomed again", his, 2);
  const again = await counted();
  check(
    again.from_shells.live_again - pointed.from_shells.live_again === 1 && again.from_shells.live === pointed.from_shells.live,
    `${mode}: the instance decided both live sockets again in one call`,
    { before: pointed.from_shells, after: again.from_shells },
  );

  // A socket that closes gives its seat back.
  his.close();
  const left = await until("the instance hears Kim's live socket closed", async () => {
    const c = await counted();
    return c.from_shells.live_left - again.from_shells.live_left >= 1 && c;
  });
  const remaining = await until("the shell object holds one socket", async () => {
    const p = await probe();
    return p?.sockets === 1 && p;
  });
  const settled = await counted();
  check(
    remaining.joined === 1 && settled.from_shells.live_left - again.from_shells.live_left === 1 && settled.from_shells.seats_left - again.from_shells.seats_left === 1,
    `${mode}: a closed live socket leaves ${aid}'s shell object and gives its seat back, in one call`,
    { remaining, before: again.from_shells, first: left.from_shells, after: settled.from_shells },
  );

  // Refused as the instance refuses it; no upgrade is the instance's.
  const upgrade = { upgrade: "websocket", connection: "Upgrade", "sec-websocket-version": "13", "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==" };
  const foreign = await send(port, "GET", `/api/artifacts/${aid}/live`, { host, origin: "http://evil.example", cookie: `clax_session=${ada}`, ...upgrade });
  check(foreign.status === 403 && foreign.json?.error?.code === "forbidden_origin", `${mode}: a foreign origin's live socket is refused 403 forbidden_origin`, { status: foreign.status, text: foreign.text.slice(0, 200) });
  const agent = await send(port, "GET", `/api/artifacts/${aid}/live`, { host, authorization: `Bearer ${TOKEN}`, "x-clax-session": "per-clax-agent", ...upgrade });
  check(agent.status === 403 && agent.json?.error?.code === "not_for_agents", `${mode}: the owner's agent's live socket is refused 403 not_for_agents`, { status: agent.status, text: agent.text.slice(0, 200) });
  const plain = await send(port, "GET", `/api/artifacts/${aid}/live`, { host, origin, cookie: `clax_session=${ada}` });
  check(plain.status === 426 && plain.headers["x-clax-served-by"] === "instance", `${mode}: a live request that is no upgrade is the instance's, 426`, { status: plain.status, by: plain.headers["x-clax-served-by"], text: plain.text.slice(0, 200) });

  // Deleting the artifact closes its live sockets.
  const gone = await owner("DELETE", `/api/artifacts/${aid}`);
  check(gone.status < 300, `${mode}: the owner deletes ${aid}`, { status: gone.status, text: gone.text.slice(0, 200) });
  const ended = await until("the owner's live socket closes", async () => hers.closed());
  check(ended.code === 4410, `${mode}: a deleted artifact's live sockets close 4410`, ended);
}

/** Check 10 (see the top), last, as it ends the owner's session: an app
 * host room socket of a session that minted no site code for its page
 * closes when that session signs out. */
async function unmintedRoom({ mode, port, host, origin, owner, shell, ada }) {
  const chart = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide chart", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Tide chart</h1>", encoding: "utf8" } } });
  check(chart.status === 201, `${mode}: the owner publishes another page declaring room`, chart.text.slice(0, 300));
  const unminted = roomSocket(`ws://${host}/api/artifacts/${chart.json.artifact.id}/room?peer=00000000000000uc`, { origin, cookie: `clax_session=${ada}` });
  await until("the unminted app host room socket is welcomed", async () => {
    if (unminted.closed()) throw new Error(`closed: ${JSON.stringify(unminted.closed())}`);
    return unminted.frames.find((f) => f.t === "welcome");
  });
  const out = await shell(ada, "POST", "/api/hosted/signout", {});
  check(out.status < 300, `${mode}: the owner signs out`, { status: out.status, text: out.text.slice(0, 200) });
  const ended = await until("the unminted app host room socket closes", async () => unminted.closed());
  check(ended.code === 4403 && ended.reason === "revoked", `${mode}: the app host room socket of a session that minted no site code closes when it signs out, revoked`, ended);
}

async function complete({ mode, want, port, host, origin, owner, shell, ada, siteHost, redeem, counted }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Ledger", capabilities: { db: {} }, files: { "index.html": { content: "<h1>Ledger</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring db`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const site = `http://${siteHost(aid)}`;
  const started = await send(port, "GET", "/_clax/session/start?next=%2F", { host: siteHost(aid) });
  const state = setCookie(started, "clax_site_state");
  const minted = await shell(ada, "POST", `/api/artifacts/${aid}/site-code`, { next: "/", partitioned: true, state });
  check(minted.status === 200 && minted.json?.src, `${mode}: the owner's shell mints a code for the Ledger`, minted.text.slice(0, 300));
  const mine = (await redeem(aid, minted.json.src, state)).site;
  check(mine, `${mode}: the owner's code redeems on the Ledger's site`, mine);
  // A page's own calls on its site, from its origin.
  const page = (method, path, body, type = "application/json") =>
    send(port, method, path, { host: siteHost(aid), origin: site, cookie: `clax_site=${mine}`, ...(body === undefined ? {} : { "content-type": type }), "user-agent": "Mozilla/5.0 (X11; Linux x86_64; rv:127.0) Gecko/20100101 Firefox/127.0" }, body);
  // An agent's draft of it, made on the app host.
  const session = await owner("POST", "/api/sessions", { harness: "claude", cwd: "/w" });
  const sid = session.json?.id ?? session.json?.session?.id;
  check(session.status < 300 && sid, `${mode}: an agent session is registered`, session.text.slice(0, 300));
  const drafted = await owner("PUT", `/api/sessions/${sid}/drafts/${aid}`, { files: { "index.html": { content: "<h1>Ledger, drafted</h1>", encoding: "utf8" } } });
  check(drafted.status === 200, `${mode}: the agent drafts the Ledger`, drafted.text.slice(0, 300));
  const drafts = await shell(ada, "GET", `/api/artifacts/${aid}/drafts`);
  const d = drafts.json?.drafts?.[0];
  check(d?.agent && d?.token, `${mode}: the owner lists the draft`, drafts.text.slice(0, 300));
  const stream = await streamOf(port, host, origin, ada, [`docs:${aid}`]);
  // Only site requests from here until the counters are read again.
  const before = await counted();

  const wrote = await page("PUT", "/_clax/api/docs/notes/n1", JSON.stringify({ data: { t: 1 } }));
  check(wrote.status === 200 && wrote.headers["x-clax-served-by"] === want, `${mode}: the page writes a document on its site, answered by the ${want}`, { status: wrote.status, by: wrote.headers["x-clax-served-by"], text: wrote.text.slice(0, 200) });
  const read = await page("GET", "/_clax/api/docs/notes/n1");
  check(read.status === 200 && read.json?.doc?.data?.t === 1, `${mode}: and reads it back there`, read.text.slice(0, 200));
  const viewed = await page("POST", "/_clax/api/analytics", JSON.stringify({ file: "index.html", version: 1 }));
  check(viewed.status === 204, `${mode}: the page reports a view on its site`, { status: viewed.status, text: viewed.text });
  const file = multipart("n.txt", "text/plain", "ledger notes");
  const up = await page("POST", "/_clax/api/assets", file.body, file.type);
  check(up.status === 201 && up.json?.asset?.id, `${mode}: the page uploads an asset on its site`, { status: up.status, text: up.text.slice(0, 300) });
  const asset = up.json.asset.id;
  const listed = await page("GET", "/_clax/api/assets");
  check(listed.status === 200 && listed.json?.assets?.some((x) => x.id === asset), `${mode}: the site lists the asset at once`, listed.text.slice(0, 300));
  const blob = await page("GET", `/_clax/blob/${asset}`);
  check(blob.status === 200 && blob.text === "ledger notes", `${mode}: the site serves its bytes`, { status: blob.status, text: blob.text.slice(0, 100) });
  const gone = await page("DELETE", `/_clax/api/assets/${asset}`);
  check(gone.status === 204, `${mode}: the page deletes the asset`, { status: gone.status, text: gone.text.slice(0, 200) });
  const relisted = await page("GET", "/_clax/api/assets");
  check(relisted.status === 200 && !relisted.json?.assets?.some((x) => x.id === asset), `${mode}: the site lists it no more`, relisted.text.slice(0, 300));
  const draftFile = await page("GET", `/_clax/draft/${d.agent}/${d.token}/`);
  check(draftFile.status === 200 && draftFile.text.includes("Ledger, drafted"), `${mode}: the draft is served on the site`, { status: draftFile.status, text: draftFile.text.slice(0, 200) });
  // With the owner's token beside the site session, as main served it.
  const ownersDraft = await send(port, "GET", `/_clax/draft/${d.agent}/${d.token}/`, { host: siteHost(aid), cookie: `clax_site=${mine}`, authorization: `Bearer ${TOKEN}` });
  check(ownersDraft.status === 200 && ownersDraft.text.includes("Ledger, drafted"), `${mode}: the draft is served on the site to the owner's token`, { status: ownersDraft.status, text: ownersDraft.text.slice(0, 200) });
  const artifact = await page("GET", "/_clax/api/artifact");
  check(artifact.status === 200 && artifact.json?.artifact?.id === aid, `${mode}: the page reads its artifact on its site, from the instance`, { status: artifact.status, text: artifact.text.slice(0, 300) });
  // The site requests are done: what reached the instance meanwhile.
  const mid = await counted();

  const heard = await until("the owner's stream hears the page's document write", async () =>
    stream.events.find((e) => e.name === "doc" && e.data.artifact_id === aid && e.data.path === "notes/n1"),
  );
  check(heard.data.version >= 1, `${mode}: the owner's stream on the app host carries the doc event`, heard);
  stream.close();
  const views = await until("the view is in the instance's totals", async () => {
    const r = await owner("GET", `/api/artifacts/${aid}/analytics`);
    return r.json?.totals?.views === 1 && r.json;
  });
  check(views.totals.visitors === 1, `${mode}: the instance counts the site's view once`, views.totals);
  // One more of the clax's alarms: nothing is handed over twice.
  const alarmed = await send(port, "POST", "/_worker/clax-alarm", { host: siteHost(aid) });
  check(alarmed.status === 200, `${mode}: the Ledger's object runs its alarm again`, { status: alarmed.status, text: alarmed.text.slice(0, 200) });
  const again = await owner("GET", `/api/artifacts/${aid}/analytics`);
  check(again.json?.totals?.views === 1 && again.json?.totals?.visitors === 1, `${mode}: after another alarm the totals did not grow`, again.json?.totals);
  const after = await counted();

  const audit = await shell(ada, "GET", `/api/audit?artifact=${aid}&limit=100`);
  const records = audit.json?.events ?? [];
  check(audit.status === 200 && JSON.stringify(records).includes("doc.write"), `${mode}: the instance's history holds the page's document write`, audit.text.slice(0, 400));
  const assets = await owner("GET", `/api/artifacts/${aid}/assets`);
  check(assets.status === 200 && !assets.json?.assets?.some((x) => x.id === asset), `${mode}: the instance holds the asset's deletion`, assets.text.slice(0, 300));
  {
    const delta = (to, k) => (to.from_claxen?.[k] ?? 0) - (before.from_claxen?.[k] ?? 0);
    const requests = mid.requests - before.requests;
    check(delta(mid, "handed") === 5, "per clax: the asset upload, its deletion, the draft's file (twice) and the artifact's read are the site requests handed to the instance", { before, mid });
    check(delta(mid, "docs") === 1, "per clax: the document write tells the instance once", { before, mid });
    check(
      requests === delta(mid, "handed") + delta(mid, "docs") + delta(mid, "views"),
      "per clax: no other site request reached the instance (thirteen site requests, six calls)",
      { requests, before, mid },
    );
    check(delta(after, "views") === 1, "per clax: the view reached the instance in one batch from the clax's alarm, and the next alarm sent none", { before, after });
    await oneRoom({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, counted });
  }
}

/** 14: a thread sent to no agent answers a waiting `mirror=true` poll,
 * and not an agent's own. */
async function mirrorWoken({ mode, port, host, origin, owner, ada }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Buoys", files: { "index.html": { content: "<h1>Buoys</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: Buoys is published`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  // Sessions of a harness whose answer says that a poll of theirs waits.
  const session = async (name) => {
    const r = await owner("POST", "/api/sessions", { harness: "antigravity", harness_session_id: `mirror-${name}`, cwd: "/tmp" });
    const sid = r.json?.session?.id;
    check(sid, `${mode}: session ${name} is registered`, r.text.slice(0, 300));
    const w = await owner("PUT", `/api/sessions/${sid}/watches/${aid}`, {});
    check(w.status === 200, `${mode}: session ${name} watches it`, w.text.slice(0, 300));
    return sid;
  };
  const poll = (sid, wait, query = "") => owner("GET", `/api/sessions/${sid}/feedback?tier=wait&wait=${wait}${query}`);
  const waits = (sid) =>
    until("the poll waits", async () => (await owner("GET", `/api/sessions/${sid}`)).json?.push?.available === true);
  const [mirror, agent] = [await session("mirror"), await session("agent")];
  const idle = await poll(mirror, 0, "&mirror=true");
  check(idle.status === 200 && !("changed" in idle.json), `${mode}: with nothing changed a mirroring poll says nothing`, idle.text.slice(0, 300));
  // One poll at a time: both are waiting before the thread is made.
  const mirroring = poll(mirror, 60, "&mirror=true");
  await waits(mirror);
  const plain = poll(agent, 10);
  await waits(agent);
  const boundary = "buoys-boundary";
  const field = (name, value) => `--${boundary}\r\ncontent-disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`;
  const form = `${field("anchor", '{"kind":"artifact"}')}${field("body", "Between people")}${field("version", "1")}--${boundary}--\r\n`;
  const thread = await send(port, "POST", `/api/artifacts/${aid}/threads`, { host, origin, "sec-fetch-site": "same-origin", cookie: `clax_session=${ada}`, "content-type": `multipart/form-data; boundary=${boundary}` }, form);
  check(thread.status === 201 && thread.json.thread.sent_to_agent === false, `${mode}: the owner starts a thread sent to no agent`, thread.text.slice(0, 300));
  const told = await mirroring;
  check(
    told.status === 200 && JSON.stringify(told.json.changed) === JSON.stringify([aid]) && told.json.feedback.length === 0 && told.json.text === null,
    `${mode}: the mirroring poll another request holds is told the artifact changed, and nothing else`,
    told.text.slice(0, 500),
  );
  const none = await plain;
  check(none.status === 200 && !("changed" in none.json) && none.json.feedback.length === 0 && none.json.text === null, `${mode}: the agent's own poll ends with nothing`, none.text.slice(0, 500));
}

async function main() {
  await build();
  pruneRuns(ROOT, 4);
  let stopping = false;
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => (stopping = true));
  if (!stopping) await run();
  summary.ok = true;
}

try {
  await main();
} finally {
  console.log(JSON.stringify(summary));
}
