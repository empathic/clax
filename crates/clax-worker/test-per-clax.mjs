// Each clax's own site server (src/clax.rs) under `wrangler dev --local`
// as a hosted Clax (HOSTED=1, `http://localhost:<port>` its public origin,
// `localhost` its site domain), over HTTP as a browser makes the requests.
// It checks that
//
// 1. a signed-in person's frame handshake (`/_clax/session/start` on the
//    site host, the shell's `POST /api/artifacts/<id>/pass` for a code,
//    the frame sent to `/_clax/session` with that code beside its state,
//    which the site redeems at the clax's shell object) signs them in,
//    and the page and its version files are served, with no request of
//    the instance's;
// 2. those site requests are answered by the artifact's own object and not
//    the instance's (the test mode's `x-clax-served-by`), a second
//    artifact's by an object of its own (`x-clax-object`);
// 3. removing the share refuses the next site request, and leaves the
//    person's site of another artifact served;
// 4. turning the link off refuses a link viewer's next site request (a
//    link pass `/site-signin` got at the top level);
// 5. wrangler restarts on the same state, the site still serves Sam with
//    no request of the instance's (its app object kept its facts), and
//    signing out refuses the next site request;
// 6. a site opened to the world answers a visitor no one admitted, from
//    its own object, also when its record had not moved to its shell
//    object (its server has the instance move it), its page's read of its
//    artifact included, with no call to the instance once it moved; a
//    visitor cookie is its site's alone, a cookie the instance's own keys
//    minted keeps the visitor ID the instance gave it, cookies made up to
//    look minted are each a new visitor, and a client's own
//    `x-clax-earlier-visitor` is ignored: none of it asks the instance
//    anything;
//    The owner's token there is answered as the instance answered it
//    (a site session still needed, a world site served), another token
//    is the gate's 401;
// 7. the site host is complete: a page's document write on its site
//    reaches the owner's stream on the app host (a `doc` event on
//    `docs:<ID>`) and the instance's audit history, and the document is
//    kept in the artifact's own object alone (`GET /_worker/app-data`),
//    where the instance's API writes it, pinned to the version the site
//    read, and the site reads that write; a page view reported
//    on the site is counted in the instance's totals; an asset a page
//    uploads is the instance's and listed on the site at once, and its
//    deletion likewise; an agent's draft is served on the site by its
//    object, from what the instance sent it; the app
//    host's room and the site's are one hub in the artifact's object (an
//    app host socket hears a site socket's peer, and the reverse), the app
//    host's caller decided by the instance once per socket, a foreign
//    origin refused as the instance refused it; and of all those site
//    requests only the asset writes and the owner's page's read of its
//    artifact (answered as the instance answers it) reach the
//    instance as requests (`from_claxen` of
//    `GET /_worker/requests`), the document write as one call telling it
//    the change after the write's answer left, the view as one batch from the clax's alarm, and nothing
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
// 14. a member who reads by their rights alone, shared nothing, is served
//     by the clax's own object once their first pass admitted them there,
//     and refused at the next request once their rights are narrowed;
// 13. a share and a link change land in the clax's shell object (src/shell.rs)
//     and in the instance's rows, which agree on the record's version, and
//     both hold them across a restart (`GET /_worker/access`);
// 12. a publish and the link turned off sent at once for one artifact,
//     round after round: once the link-off is answered, whatever the
//     publish's own request is doing, the link viewer's next site request
//     is refused;
// 15. a site room socket whose pass's renewal goes unanswered (the test
//     routes' gate, `POST /_worker/clax-renewals`) is held (rule 10): what
//     its page sends waits in its object's storage and reaches no one,
//     and it is sent nothing of its rooms; once the renewal is answered,
//     its object's alarm finds it stays, and what each side sent arrives;
//     refused, it closes 4403 and what it sent reaches no one.
// 16. a browser's requests of a clax's live side and reads that carry the
//     instance's ticket for its session (`POST /api/hosted/ticket`) are
//     answered by the clax's shell object (`x-clax-served-by: shell`):
//     its versions, one version, its files and its assets, its presence
//     (a focused tab's engagement reaching the instance once, not per
//     report),
//     and its own stream (opened with `?ticket=`), on which a version
//     published through the instance arrives; the same reads with no
//     ticket are the instance's, as before; a ticket that does not verify
//     is 401 there, one of a session that does not read the clax 404, and
//     a ticket beside an `Authorization` goes to the instance; removing
//     the share closes that session's own stream of the clax and refuses
//     its next ticketed read, and no one else's stream closes.
// 17. a browser session's `/api/stream` names each clax's own stream in
//     its `ready`, and still does once the instance's server is rebuilt
//     (`POST /_worker/hibernate`) and the stream it kept is reopened: a
//     reopened stream that named none would send the clax's topics, its
//     live seat among them, back to the instance's seats.
// 18. a clax's threads held by its shell object (src/shell.rs, The clax's
//     threads): none moved before a thread request (`GET /_worker/threads`
//     says none, and no thread store); the first one, through the
//     instance, moves them there; a ticketed list and one thread are
//     answered by the shell object from its thread store, and the same
//     reads with no ticket by the instance from there, each the same;
//     writes through the instance and ticketed writes at the shell object
//     are made at its store; a clip is read from there; a ticketed comment
//     naming `@agent` reaches a watching agent's session once, and the
//     instance's gallery topic carries the thread it changed; a comment on a
//     live page moves the page's threads to its shell object, a later one is
//     made there and a repeated pick finds it; an agent's reply by the
//     token reaches the shell object's store and a comment after it is
//     delivered once; a person's ticketed thread write is refused there
//     once their share is removed, and once they are revoked; once the clax
//     is deleted its shell object holds no thread store.
//
// Requests go to wrangler's 127.0.0.1 with the `Host` set explicitly
// (node:http), as test-feedback.mjs sends them. Prints one line per check
// and a JSON summary; exits non-zero on the first failure.
// `node test-per-clax.mjs --no-build` skips the build.

import { createHash, createHmac, randomBytes } from "node:crypto";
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

/** A visitor cookie's secret the instance's own keys mint
 * (`clax_http::site_access::mint_visitor_secret` under
 * `VisitorKeys::of_token(token)`), as before each clax had keys of its own. */
function earlierCookie(token) {
  const key = createHash("sha256").update(`clax site visitor cookie\n${token}`).digest();
  const nonce = randomBytes(16).toString("base64url").slice(0, 22);
  const mac = createHmac("sha256", key).update(nonce).digest().subarray(0, 16).toString("hex");
  return `${nonce}.${mac}`;
}

/** The visitor ID the instance computes for visitor secret `secret` on
 * artifact `aid`'s site (`clax_http::site_access::visitor_id`). */
function earlierVisitorId(token, secret, aid) {
  const key = createHash("sha256").update(`clax site visitor ID\n${token}`).digest();
  return "v_" + createHmac("sha256", key).update(`${secret} ${aid}`).digest("hex").slice(0, 22);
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
    /** Redeems `src` on `aid`'s site host beside a state cookie holding
     * `secret`: the site cookie, or "". */
    const redeem = async (aid, src, secret) => {
      const path = src.slice(src.indexOf("/_clax/session"));
      const r = await send(port, "GET", path, { host: siteHost(aid), cookie: `clax_site_state=${secret}` });
      return { r, site: setCookie(r, "clax_site") };
    };
    /** A state `aid`'s site issues (`/_clax/session/start`): the secret
     * its cookie holds, and the hash its page hands out, which addresses
     * and pass requests carry. */
    const issued = async (aid) => {
      const started = await send(port, "GET", "/_clax/session/start?next=%2F", { host: siteHost(aid) });
      return { started, secret: setCookie(started, "clax_site_state"), state: /"state":"([A-Za-z0-9_-]+)"/.exec(started.text)?.[1] ?? "" };
    };
    /** The frame's handshake on `aid`'s site for the shell of session
     * `cookie`: the state from `/_clax/session/start`, a pass from the
     * shell's `POST /api/artifacts/<id>/pass` with it for a code, and the
     * frame sent to `/_clax/session` with both, beside the state; the site
     * cookie, or "". */
    const framed = async (cookie, aid) => {
      const { started, secret, state } = await issued(aid);
      const minted = await shell(cookie, "POST", `/api/artifacts/${aid}/pass`, { state });
      const q = new URLSearchParams({ code: minted.json?.code ?? "", state, next: "/" });
      const r = await send(port, "GET", `/_clax/session?${q}`, { host: siteHost(aid), "sec-fetch-dest": "iframe", cookie: `clax_site_state=${secret}` });
      return { started, state, minted, r, site: setCookie(r, "clax_site") };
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
      const { started, state, minted, r, site } = await framed(sam, aid);
      check(started.status === 200 && state, `${mode}: ${aid}'s frame starts its handshake on the site host`, { status: started.status, text: started.text.slice(0, 200) });
      check(started.headers["x-clax-served-by"] === want, `${mode}: the handshake's start is answered by the ${want}`, started.headers["x-clax-served-by"]);
      check(minted.status === 200 && minted.json?.code && !minted.json?.pass, `${mode}: the shell gets Sam a code for a pass for ${aid}`, { status: minted.status, text: minted.text.slice(0, 300) });
      check(r.status === 302 && site?.startsWith("f."), `${mode}: the frame sets the pass on ${aid}'s site host`, { status: r.status, cookies: r.headers["set-cookie"] });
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
    let before = await counted();
    const objA = await served(a, samA, "Harbour log");
    let after = await counted();
    check(after.requests === before.requests, `${mode}: Sam's site requests reach the instance not once`, { before, after });
    const samB = await frame(b);
    const objB = await served(b, samB, "Tide tables");
    const app = await owner("GET", "/api/artifacts");
    check(app.headers["x-clax-served-by"] === "instance", `${mode}: the app host is the instance's`, app.headers["x-clax-served-by"]);
    check(objA !== objB && objA !== app.headers["x-clax-object"] && objB !== app.headers["x-clax-object"], "per clax: each artifact's site has an object of its own, not the instance's", { objA, objB, instance: app.headers["x-clax-object"] });

    // 3. Removing the share refuses the next request; the other site stays.
    const removed = await shell(ada, "DELETE", `/api/hosted/artifacts/${a}/shares/${shareA}`);
    check(removed.status === 200, `${mode}: the owner removes Sam's share of ${a}`, removed.text.slice(0, 300));
    const unshared = await onSite(a, "/", samA);
    check(unshared.status === 401, `${mode}: the next site request after the share's removal is refused`, { status: unshared.status, text: unshared.text.slice(0, 200) });
    const other = await onSite(b, "/", samB);
    check(other.status === 200, `${mode}: Sam's site of the other artifact is still served`, { status: other.status, text: other.text.slice(0, 200) });

    // 4. A link viewer's code from the top level; the link turned off.
    const link = await shell(ada, "PUT", `/api/hosted/artifacts/${a}/link`, { access: "viewer" });
    check(link.status === 200, `${mode}: the owner shares ${a} by link`, link.text.slice(0, 300));
    const { secret, state } = await issued(a);
    const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(a))}&next=%2F&state=${state}`, { host });
    check(signin.status === 302 && signin.headers.location?.includes("/_clax/session?code="), `${mode}: /site-signin gets a link viewer a code for a link pass`, { status: signin.status, location: signin.headers.location });
    const viewer = (await redeem(a, signin.headers.location, secret)).site;
    const read = await onSite(a, "/", viewer);
    check(read.status === 200 && read.headers["x-clax-served-by"] === want, `${mode}: the link viewer reads ${a}'s site from the ${want}`, { status: read.status, by: read.headers["x-clax-served-by"] });
    const off = await shell(ada, "PUT", `/api/hosted/artifacts/${a}/link`, { access: null });
    check(off.status === 200, `${mode}: the owner turns the link off`, off.text.slice(0, 300));
    const gone = await onSite(a, "/", viewer);
    check(gone.status === 401, `${mode}: the next site request after the link is off is refused`, { status: gone.status, text: gone.text.slice(0, 200) });

    // 14. A member who reads by their rights alone, shared nothing: their
    // first pass admits them at the clax's own object, which serves them;
    // their rights narrowed reach it, and the next request is refused.
    const c = await publish("Survey notes");
    const rights = (r) => shell(ada, "PUT", `/api/people/${samPid}/rights`, { rights: r });
    const widened = await rights([{ type: "clax-artifacts", actions: ["read"], locations: ["*"] }]);
    check(widened.status === 200, `${mode}: the owner lets Sam read every artifact`, widened.text.slice(0, 300));
    const samC = await frame(c);
    await served(c, samC, "Survey notes");
    const narrowed = await rights([]);
    check(narrowed.status === 200, `${mode}: the owner takes Sam's rights back`, narrowed.text.slice(0, 300));
    const byRights = await onSite(c, "/", samC);
    check(byRights.status === 401, `${mode}: the next site request after Sam's rights narrowed is refused`, { status: byRights.status, text: byRights.text.slice(0, 200) });

    // 13. The share and the link changes are in the shell object and the
    // instance's rows alike.
    const accessOf = (aid) => owner("GET", `/_worker/access?artifact=${aid}`).then((r) => r.json);
    const linkB = await shell(ada, "PUT", `/api/hosted/artifacts/${b}/link`, { access: "commenter" });
    check(linkB.status === 200, `${mode}: the owner shares ${b} by link`, linkB.text.slice(0, 300));
    const agree = (x, what) => {
      const { instance: i, shell: sh } = x ?? {};
      check(
        i?.moved && sh && i.version === sh.version && JSON.stringify(i.shares) === JSON.stringify(sh.record.shares) && i.link === sh.record.link && i.world === sh.record.world,
        `${mode}: ${what}: the shell object and the instance's rows hold one record`,
        x,
      );
      return x;
    };
    const atB = agree(await accessOf(b), `${b} shared with Sam and by link`);
    check(
      JSON.stringify(atB.shell.record.shares) === JSON.stringify([[samPid, "viewer"]]) && atB.shell.record.link === "commenter",
      `${mode}: ${b}'s shell object holds Sam's share and the link`,
      atB,
    );
    const atA = agree(await accessOf(a), `${a} after the share's removal and the link off`);
    check(atA.shell.record.shares.length === 0 && atA.shell.record.link === null && atA.shell.version >= 4, `${mode}: ${a}'s shell object holds neither the share nor the link`, atA);

    // 8. Before every artifact has its copy: a clax's object with none asks
    // for it once, and answers as for an artifact that does not exist when
    // there is none.
    await beforeEveryCopy({ mode, want, port, owner, onSite, counted, publish, a });

    // 5. A restart, then signing out.
    await w.stop();
    w = await start(dir, config, 2, port);
    before = await counted();
    const still = await onSite(b, "/", samB);
    check(still.status === 200, `${mode}: after a restart Sam's site of ${b} is served`, { status: still.status, text: still.text.slice(0, 200) });
    after = await counted();
    // The new Worker isolate asks once where the copies stand
    // (`site_copies_asked`); the site request itself asks the instance
    // nothing.
    const asked = after.site_copies_asked - before.site_copies_asked;
    check(after.requests - before.requests === asked && Object.keys(after.from_claxen).every((k) => after.from_claxen[k] === before.from_claxen[k]), `${mode}: after a restart Sam's site request reaches the instance not once`, { before, after });
    const afterB = agree(await accessOf(b), `${b} after a restart`);
    check(JSON.stringify(afterB) === JSON.stringify(atB), `${mode}: ${b}'s record is as it was before the restart`, { before: atB, after: afterB });
    const afterA = agree(await accessOf(a), `${a} after a restart`);
    check(afterA.shell.version === atA.shell.version, `${mode}: ${a}'s record is as it was before the restart`, { before: atA, after: afterA });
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
    // The page's read of its artifact, a visitor's: its own object's alone.
    {
      const before = await counted();
      const read = await send(port, "GET", "/_clax/api/artifact", { host: siteHost(open), origin: `http://${siteHost(open)}` });
      check(read.status === 200 && read.json?.artifact?.id === open && read.json?.artifact?.title === "Open log" && read.headers["x-clax-served-by"] === want, `${mode}: a visitor's page reads its artifact from its object`, { status: read.status, text: read.text.slice(0, 300) });
      const after = await counted();
      check(after.requests === before.requests, `${mode}: a visitor's read of the artifact reaches the instance not at all`, { before, after });
      // Its visitor cookie is its site's alone: another site open to the
      // world replaces it, and asks the instance nothing.
      const minted = setCookie(read, "clax_visitor");
      const whoami = (aid, cookie, extra = {}) => send(port, "GET", "/_clax/api/whoami", { host: siteHost(aid), origin: `http://${siteHost(aid)}`, ...extra, ...(cookie ? { cookie: `clax_visitor=${cookie}` } : {}) });
      const here = await whoami(open, minted);
      check(minted && here.status === 200 && here.json?.kind === "visitor" && !setCookie(here, "clax_visitor"), `${mode}: ${open}'s visitor cookie is taken there`, { minted, status: here.status, json: here.json });
      const other = await publish("Open chart");
      const openedToo = await owner("PATCH", `/api/artifacts/${other}`, { site_access: "world" });
      check(openedToo.status === 200, `${mode}: the owner opens ${other}'s site to the world`, openedToo.text.slice(0, 300));
      await whoami(other, null);
      const c0 = await counted();
      const there = await whoami(other, minted);
      const replaced = setCookie(there, "clax_visitor");
      check(there.status === 200 && replaced && replaced !== minted && there.json?.id !== here.json?.id, `${mode}: ${open}'s visitor cookie is no visitor's at ${other}: replaced, a new visitor`, { status: there.status, json: there.json });
      const again = await whoami(other, minted);
      check(setCookie(again, "clax_visitor"), `${mode}: and again`, again.headers);
      // A cookie the instance's own keys minted before each clax had its
      // own: the visitor ID it stood for, as the instance computes it, the
      // cookie kept, by what the Worker tells the object.
      const earlier = earlierCookie(TOKEN);
      const earlierId = earlierVisitorId(TOKEN, earlier, open);
      for (let i = 0; i < 3; i++) {
        const r = await whoami(open, earlier);
        check(r.status === 200 && r.json?.id === earlierId && !setCookie(r, "clax_visitor"), `${mode}: an earlier visitor keeps their ID on ${open} (${i})`, { status: r.status, json: r.json, want: earlierId, cookies: r.headers["set-cookie"] });
      }
      // Cookies made up to look minted: each a new visitor.
      for (let i = 0; i < 200; i++) {
        const fake = `${String(i).padStart(22, "0")}.${i.toString(16).padStart(32, "0")}`;
        const r = await whoami(open, fake);
        if (!(r.status === 200 && setCookie(r, "clax_visitor") && r.json?.id !== earlierId)) {
          check(false, `${mode}: a made-up cookie is a new visitor's (${i})`, { status: r.status, json: r.json });
        }
      }
      check(true, `${mode}: 200 made-up cookies are each a new visitor`);
      // The Worker's header, sent by a client, is no one's word.
      const spoofed = await whoami(open, null, { "x-clax-earlier-visitor": earlierId });
      check(spoofed.status === 200 && spoofed.json?.id !== earlierId && setCookie(spoofed, "clax_visitor"), `${mode}: a client's own x-clax-earlier-visitor is ignored`, { status: spoofed.status, json: spoofed.json });
      const spoofedToo = await whoami(open, "someone-elses.id", { "x-clax-earlier-visitor": earlierId });
      check(spoofedToo.status === 200 && spoofedToo.json?.id !== earlierId, `${mode}: and so beside a cookie no one minted`, { status: spoofedToo.status, json: spoofedToo.json });
      const c1 = await counted();
      check(c1.requests === c0.requests && c1.site_copies_asked === c0.site_copies_asked, `${mode}: none of those visitor cookies asked the instance anything`, { c0, c1 });
    }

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
    await complete({ mode, want, port, host, origin, owner, shell, ada, siteHost, redeem, framed, counted });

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
      check(after.requests === before.requests && after.site_copies_asked === 1, "per clax: after every artifact has its copy, missing sites cost the instance no call", { taken: after.requests > before.requests ? after.seen.slice(before.requests - after.requests) : [], before, after });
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

    // 15. A site room socket held for its pass's renewal.
    await heldRoom({ mode, port, shell, owner, ada, samPid, siteHost, framed, onSite });

    // 11. Two changes at once to an artifact a hosted session's room
    // socket is open on.
    await racingChanges({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, issued, framed, onSite });

    // 12. A publish and the link turned off at once, many times.
    await linkOffWhilePublishing({ mode, port, owner, shell, ada, siteHost, redeem, issued, framed, onSite });

    // 16. A clax's live side and reads, by a ticket: its shell object.
    await shellObject({ mode, port, host, origin, owner, shell, ada, publish });

    // 17. A browser session's stream, reopened after the instance's wake.
    await streamAfterWake({ mode, host, origin, owner, ada });

    // 18. A clax's threads, held by its shell object.
    await shellThreads({ mode, port, host, origin, owner, shell, ada, publish });

    // 10. An app host room socket of a session that minted no site code.
    await unmintedRoom({ mode, port, host, origin, owner, shell, ada });

    // 6, last: an open clax whose record had not moved.
    await unmovedOpen({ mode, port, owner, onSite, counted, publish, siteHost });
  } finally {
    await w.stop();
  }
}

/** A WebSocket on the app host at `path`, as the shell opens it with a
 * ticket in its address: each SSE block's `{name, data}` (`events`), how
 * it ended (`ended()`), and `close`. */
async function socketOn(host, origin, path, headers = {}) {
  const ws = new WebSocket(`ws://${host}${path}`, { headers: { origin, ...headers } });
  const events = [];
  let ended = null;
  let open = false;
  ws.onopen = () => (open = true);
  ws.onclose = (e) => (ended = { code: e.code, reason: e.reason });
  ws.onerror = (e) => (ended ??= { error: String(e.message ?? e.type) });
  ws.onmessage = (e) => {
    const text = String(e.data);
    const name = /^event: (.*)$/m.exec(text)?.[1];
    const data = /^data: (.*)$/m.exec(text)?.[1];
    if (name && data) events.push({ name, data: JSON.parse(data) });
  };
  await until(`${path.split("?")[0]} opens`, async () => {
    if (ended) throw new Error(`${path.split("?")[0]} ended: ${JSON.stringify(ended)}`);
    return open;
  });
  return { events, ended: () => ended, close: () => ws.close() };
}

/** Check 17 (see the top): the `ready` of a browser session's `/api/stream`
 * names each clax's own stream again once the instance woke. */
async function streamAfterWake({ mode, host, origin, owner, ada }) {
  const st = await socketOn(host, origin, "/api/stream", { cookie: `clax_session=${ada}` });
  const readies = () => st.events.filter((e) => e.name === "ready");
  await until("the session's stream says ready", async () => readies().length > 0);
  check(typeof readies()[0].data.clax_stream === "string", `${mode}: a session's stream names each clax's own stream`, readies()[0].data);
  const hib = await owner("POST", "/_worker/hibernate");
  check(hib.status === 200, `${mode}: the instance is rebuilt on the same storage`, hib.status);
  // Its next request (not a test route, answered before any) reopens the
  // stream it kept, with a new `ready`.
  await owner("GET", "/api/artifacts");
  await until("the reopened stream says ready", async () => {
    if (st.ended()) throw new Error(`the stream ended: ${JSON.stringify(st.ended())}`);
    return readies().length > 1;
  });
  const again = readies().at(-1).data;
  check(again.clax_stream === readies()[0].data.clax_stream, `${mode}: after the wake its reopened stream names each clax's own stream again`, again);
  st.close();
}

/** Check 16 (see the top): a clax's live side and reads, by a ticket. */
async function shellObject({ mode, port, host, origin, owner, shell, ada, publish }) {
  // Sam signed out under 5: Kai, a member of this check's own.
  const invite = await shell(ada, "POST", "/api/people/invites", { name: "Kai" });
  const code = String(invite.json?.invite?.command ?? "").split("/").pop();
  const joined = await shell(null, "POST", `/api/hosted/invites/${code}/accept`, {});
  const sam = setCookie(joined, "clax_session");
  check(joined.status === 200 && sam, `${mode}: Kai joins and holds a session`, { status: joined.status, text: joined.text.slice(0, 300) });
  const samPid = (await shell(sam, "GET", "/api/hosted/me")).json?.person?.public_id;
  const ticketOf = async (cookie) => {
    const r = await shell(cookie, "POST", "/api/hosted/ticket", {});
    check(r.status === 200 && r.json?.ticket, `${mode}: the instance issues a ticket`, { status: r.status, text: r.text.slice(0, 200) });
    return r.json.ticket;
  };
  /** A request of the shell's page with session `cookie` and `ticket`. */
  const ticketed = (cookie, ticket, method, path, body, extra = {}) =>
    send(
      port,
      method,
      path,
      { host, origin, "sec-fetch-site": "same-origin", "content-type": "application/json", cookie: `clax_session=${cookie}`, "x-clax-ticket": ticket, ...extra },
      body === undefined ? undefined : JSON.stringify(body),
    );
  const c = await publish("Shell reads");
  const shared = await shell(ada, "PUT", `/api/hosted/artifacts/${c}/shares`, { person: samPid, access: "viewer" });
  check(shared.status === 200, `${mode}: the owner shares ${c} with Kai`, shared.text.slice(0, 300));
  const samTicket = await ticketOf(sam);
  const adaTicket = await ticketOf(ada);

  for (const path of ["/versions", "/versions/1", "/files", "/assets"]) {
    const r = await ticketed(sam, samTicket, "GET", `/api/artifacts/${c}${path}`);
    check(r.status === 200 && r.headers["x-clax-served-by"] === "shell", `${mode}: ${path} with a ticket is answered by the clax's shell object`, { status: r.status, by: r.headers["x-clax-served-by"], text: r.text.slice(0, 200) });
    const plain = await shell(sam, "GET", `/api/artifacts/${c}${path}`);
    check(plain.status === 200 && plain.headers["x-clax-served-by"] === "instance", `${mode}: ${path} without one is the instance's, as before`, { status: plain.status, by: plain.headers["x-clax-served-by"] });
    check(path === "/versions/1" || r.text === plain.text, `${mode}: ${path} answers the same at both`, { shell: r.text.slice(0, 200), instance: plain.text.slice(0, 200) });
  }
  const bad = await ticketed(sam, "not-a-ticket", "GET", `/api/artifacts/${c}/versions`);
  check(bad.status === 401 && bad.headers["x-clax-served-by"] === "shell", `${mode}: a ticket that does not verify is 401 at the shell object`, { status: bad.status, by: bad.headers["x-clax-served-by"], text: bad.text.slice(0, 200) });
  const apart = await publish("Kept from Kai");
  const notHis = await ticketed(sam, samTicket, "GET", `/api/artifacts/${apart}/versions`);
  check(notHis.status === 404 && notHis.headers["x-clax-served-by"] === "shell", `${mode}: a session that does not read the clax gets 404 there`, { status: notHis.status, by: notHis.headers["x-clax-served-by"], text: notHis.text.slice(0, 200) });
  const withToken = await ticketed(sam, samTicket, "GET", `/api/artifacts/${c}/versions`, undefined, { authorization: `Bearer ${TOKEN}` });
  check(withToken.headers["x-clax-served-by"] === "instance", `${mode}: a ticket beside an Authorization goes to the instance`, { status: withToken.status, by: withToken.headers["x-clax-served-by"] });

  const told = async () => (await owner("GET", "/_worker/requests")).json.from_claxen;
  const beforeHere = await told();
  const here = await ticketed(sam, samTicket, "PUT", `/api/artifacts/${c}/presence`, { state: "here", tab: "s1", focused: true });
  check(here.status === 200 && here.headers["x-clax-served-by"] === "shell", `${mode}: Kai's presence on ${c} is reported to its shell object`, { status: here.status, by: here.headers["x-clax-served-by"], text: here.text.slice(0, 200) });
  const again = await ticketed(sam, samTicket, "PUT", `/api/artifacts/${c}/presence`, { state: "here", tab: "s1", focused: true });
  const afterHere = await told();
  check(again.status === 200 && afterHere.engaged - beforeHere.engaged === 1, `${mode}: Kai's engagement reaches the instance once, not per report`, { before: beforeHere, after: afterHere });

  const own = async (cookie, ticket) => {
    const st = await socketOn(host, origin, `/api/artifacts/${c}/stream?ticket=${encodeURIComponent(ticket)}`);
    const ready = await until(`${c}'s own stream says ready`, async () => st.events.find((e) => e.name === "ready"));
    const sub = await ticketed(cookie, ticket, "POST", `/api/artifacts/${c}/stream/${ready.data.stream}`, { subscribe: [`artifact:${c}`, `presence:${c}`], unsubscribe: [] });
    check(sub.status === 200 && sub.headers["x-clax-served-by"] === "shell", `${mode}: the subscription to ${c}'s topics is its shell object's`, { status: sub.status, by: sub.headers["x-clax-served-by"], text: sub.text.slice(0, 200) });
    return st;
  };
  const samStream = await own(sam, samTicket);
  const adaStream = await own(ada, adaTicket);
  const v = await owner("POST", `/api/artifacts/${c}/versions`, { if_version: 1, files: { "index.html": { content: "<h1>Shell reads, again</h1>", encoding: "utf8" } } });
  check(v.status === 201, `${mode}: a version of ${c} is published through the instance`, v.text.slice(0, 300));
  await until("the version reaches the clax's own stream", async () => samStream.events.some((e) => e.name === "version" && e.data.artifact_id === c && e.data.n === 2));
  check(true, `${mode}: the instance's version arrives on the clax's own stream`);

  const removed = await shell(ada, "DELETE", `/api/hosted/artifacts/${c}/shares/${shared.json.share.id}`);
  check(removed.status < 300, `${mode}: the owner removes Kai's share of ${c}`, { status: removed.status, text: removed.text.slice(0, 200) });
  const ended = await until("Kai's own stream of the clax closes", async () => samStream.ended());
  check(ended.code !== undefined, `${mode}: Kai's own stream of the clax closes once the share is removed`, ended);
  check(adaStream.ended() === null, `${mode}: and the owner's stays open`, adaStream.ended());
  const after = await ticketed(sam, await ticketOf(sam), "GET", `/api/artifacts/${c}/versions`);
  check(after.status === 404 && after.headers["x-clax-served-by"] === "shell", `${mode}: Kai's next ticketed read of ${c} is refused there`, { status: after.status, by: after.headers["x-clax-served-by"], text: after.text.slice(0, 200) });
  adaStream.close();
}

/** Check 18 (see the top): a clax's threads, held by its shell object. */
async function shellThreads({ mode, port, host, origin, owner, shell, ada, publish }) {
  const c = await publish("Shell threads");
  const boundary = "clax-" + Math.random().toString(36).slice(2);
  const part = (name, value) => `--${boundary}\r\ncontent-disposition: form-data; name="${name}"\r\n\r\n${value}\r\n`;
  const anchor = { kind: "element", selector: "main", quote: null, prefix: null, suffix: null, html_hash: null, rect: null, custom_name: null, file: "index.html" };
  const form = (fields) => Object.entries(fields).map(([k, v]) => part(k, v)).join("") + `--${boundary}--\r\n`;
  const multipart = (method, path, body) =>
    send(port, method, path, { host, authorization: `Bearer ${TOKEN}`, "content-type": `multipart/form-data; boundary=${boundary}` }, body);
  const unmoved = await owner("GET", `/_worker/threads?artifact=${c}`);
  check(unmoved.status === 200 && unmoved.json?.state === null && unmoved.json?.held === false, `${mode}: no thread of ${c} moved before a thread request`, unmoved.text);
  const made = await multipart("POST", `/api/artifacts/${c}/threads`, form({ anchor: JSON.stringify(anchor), body: "Held by the shell", version: "1" }));
  const tid = made.json?.thread?.id ?? made.json?.id;
  check(made.status === 201 && tid, `${mode}: the owner opens a thread on ${c}`, { status: made.status, text: made.text.slice(0, 300) });
  const state = await owner("GET", `/_worker/threads?artifact=${c}`);
  check(state.json?.state === "moved" && state.json?.held === true, `${mode}: the first thread request moved ${c}'s threads to its shell object`, state.text);
  const ticket = (await shell(ada, "POST", "/api/hosted/ticket", {})).json?.ticket;
  check(Boolean(ticket), `${mode}: the instance issues the owner a ticket`, ticket);
  const ticketed = (path) => send(port, "GET", path, { host, origin, "sec-fetch-site": "same-origin", cookie: `clax_session=${ada}`, "x-clax-ticket": ticket });
  const reads = [`/api/artifacts/${c}/threads`, `/api/artifacts/${c}/threads/${tid}`];
  for (const path of reads) {
    const plain = await shell(ada, "GET", path);
    check(plain.status === 200 && plain.headers["x-clax-served-by"] === "instance" && plain.text.includes("Held by the shell"), `${mode}: ${path} without a ticket is the instance's, read from the shell object`, { status: plain.status, by: plain.headers["x-clax-served-by"], text: plain.text.slice(0, 400) });
    const r = await ticketed(path);
    check(r.status === 200 && r.headers["x-clax-served-by"] === "shell", `${mode}: ${path} with a ticket is answered by the clax's shell object`, { status: r.status, by: r.headers["x-clax-served-by"], text: r.text.slice(0, 200) });
    check(r.text === plain.text, `${mode}: and as the instance answers it`, { shell: r.text.slice(0, 400), instance: plain.text.slice(0, 400) });
  }
  // Writes: through the instance (the owner's token), handed to the
  // shell object's store; with a ticket, made at the shell object itself.
  const write = await owner("POST", `/api/artifacts/${c}/threads/${tid}/comments`, { body: "A reply" });
  check(write.status === 201 && write.json?.comment?.body === "A reply", `${mode}: a comment on moved threads through the instance is made at the clax's store`, { status: write.status, text: write.text.slice(0, 300) });
  const ticketedWrite = (method, path, body, type = "application/json") =>
    send(port, method, path, { host, origin, "sec-fetch-site": "same-origin", cookie: `clax_session=${ada}`, "x-clax-ticket": ticket, ...(body === undefined ? {} : { "content-type": type }) }, body);
  const commented = await ticketedWrite("POST", `/api/artifacts/${c}/threads/${tid}/comments`, JSON.stringify({ body: "A ticketed reply" }));
  check(commented.status === 201 && commented.headers["x-clax-served-by"] === "shell" && commented.json?.comment?.body === "A ticketed reply", `${mode}: a ticketed comment is made at the clax's shell object`, { status: commented.status, by: commented.headers["x-clax-served-by"], text: commented.text.slice(0, 300) });
  const resolved = await ticketedWrite("POST", `/api/artifacts/${c}/threads/${tid}/resolve`, "{}");
  check(resolved.status === 200 && resolved.headers["x-clax-served-by"] === "shell" && resolved.json?.thread?.status === "resolved", `${mode}: a ticketed resolve is made at the clax's shell object`, { status: resolved.status, by: resolved.headers["x-clax-served-by"], text: resolved.text.slice(0, 300) });
  const reopened = await ticketedWrite("POST", `/api/artifacts/${c}/threads/${tid}/reopen`, "{}");
  check(reopened.status === 200 && reopened.headers["x-clax-served-by"] === "shell" && reopened.json?.thread?.status === "open", `${mode}: a ticketed reopen is made at the clax's shell object`, { status: reopened.status, by: reopened.headers["x-clax-served-by"], text: reopened.text.slice(0, 300) });
  const opened = await ticketedWrite("POST", `/api/artifacts/${c}/threads`, form({ anchor: JSON.stringify(anchor), body: "Opened at the shell", version: "1" }), `multipart/form-data; boundary=${boundary}`);
  const other = opened.json?.thread?.id;
  check(opened.status === 201 && opened.headers["x-clax-served-by"] === "shell" && other, `${mode}: a ticketed new thread is made at the clax's shell object`, { status: opened.status, by: opened.headers["x-clax-served-by"], text: opened.text.slice(0, 300) });
  const seen = await shell(ada, "GET", `/api/artifacts/${c}/threads`);
  check(seen.status === 200 && seen.headers["x-clax-served-by"] === "instance" && seen.text.includes("A ticketed reply") && seen.text.includes("Opened at the shell"), `${mode}: the instance reads the ticketed writes from the clax's store`, { status: seen.status, text: seen.text.slice(0, 400) });
  const deleted = await ticketedWrite("DELETE", `/api/artifacts/${c}/threads/${other}`);
  check(deleted.status === 200 && deleted.headers["x-clax-served-by"] === "shell" && deleted.json?.deleted === true, `${mode}: a ticketed delete is made at the clax's shell object`, { status: deleted.status, by: deleted.headers["x-clax-served-by"], text: deleted.text.slice(0, 300) });
  const gone = await shell(ada, "GET", `/api/artifacts/${c}/threads/${other}`);
  check(gone.status === 404, `${mode}: and the instance finds the thread gone`, { status: gone.status, text: gone.text.slice(0, 200) });

  // A clip, kept by the thread's store, read through the instance.
  const png = Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), Buffer.from("clax-test-clip")]);
  const clipped = await multipart(
    "POST",
    `/api/artifacts/${c}/threads`,
    Buffer.concat([
      Buffer.from(part("anchor", JSON.stringify(anchor)) + part("body", "Clipped") + part("version", "1")),
      Buffer.from(`--${boundary}\r\ncontent-disposition: form-data; name="clip"; filename="clip.png"\r\ncontent-type: image/png\r\n\r\n`),
      png,
      Buffer.from(`\r\n--${boundary}--\r\n`),
    ]),
  );
  const ctid = clipped.json?.thread?.id;
  check(clipped.status === 201 && ctid, `${mode}: the owner opens a clipped thread on ${c}`, { status: clipped.status, text: clipped.text.slice(0, 300) });
  const clip = await owner("GET", `/api/artifacts/${c}/threads/${ctid}/clip`);
  check(clip.status === 200 && clip.text.includes("clax-test-clip"), `${mode}: the moved thread's clip is read from its store`, { status: clip.status, text: clip.text.slice(0, 100) });

  // A ticketed comment naming `@agent`: made at the shell object, sent at
  // the instance once, and told to the instance's stream.
  const session = await owner("POST", "/api/sessions", { harness: "claude", cwd: "/w" });
  const sid = session.json?.id ?? session.json?.session?.id;
  check(session.status < 300 && sid, `${mode}: an agent session is registered`, session.text.slice(0, 300));
  const watched = await owner("PUT", `/api/sessions/${sid}/watches/${c}`, {});
  check(watched.status < 300, `${mode}: the agent watches ${c}`, { status: watched.status, text: watched.text.slice(0, 300) });
  // The clax's thread events reach the instance's own subscribers: its
  // gallery topic carries a thread's changes (a clax's own topics are its
  // shell object's stream's).
  const stream = await streamOf(port, host, origin, ada, ["gallery"]);
  const toldBefore = (await owner("GET", "/_worker/requests")).json?.from_claxen;
  const asked = await ticketedWrite("POST", `/api/artifacts/${c}/threads/${tid}/comments`, JSON.stringify({ body: "@agent make it blue" }));
  check(asked.status === 201 && asked.headers["x-clax-served-by"] === "shell", `${mode}: a ticketed comment naming @agent is made at the clax's shell object`, { status: asked.status, by: asked.headers["x-clax-served-by"], text: asked.text.slice(0, 300) });
  const handed = async () => {
    const r = await owner("GET", `/api/sessions/${sid}/feedback?tier=piggyback`);
    return (r.json?.feedback ?? []).map((f) => f.body);
  };
  const first = await until("the agent is handed the ticketed @agent comment", async () => {
    const got = await handed();
    return got.includes("@agent make it blue") ? got : null;
  });
  check(first.filter((b) => b === "@agent make it blue").length === 1, `${mode}: the agent is handed the ticketed @agent comment`, first);
  const again = await handed();
  check(!again.includes("@agent make it blue"), `${mode}: and once`, again);
  await until("the shell object tells the instance of the comment", async () => (await owner("GET", "/_worker/requests")).json?.from_claxen?.docs > toldBefore.docs);
  check(true, `${mode}: the shell object tells the instance of the thread it changed`);
  // The gallery's thread event: the thread's summary, its comments
  // counted, the ticketed one among them.
  const heard = await until("the instance's gallery hears the thread the ticketed comment changed", async () => stream.events.find((e) => e.name === "thread" && e.data.thread_id === tid && e.data.comments >= 4));
  check(heard.data.artifact_id === c, `${mode}: the instance's stream carries the thread change written at the shell object`, heard.data);
  stream.close();

  // A comment on a live page, through the instance: the page's threads
  // move to its shell object at its first comment, a later one is made
  // there, and the same element pick sent again finds the thread it made.
  const liveUrl = "http://localhost:5173/notes";
  const liveForm = (body, pick) => form({ url: liveUrl, title: "Notes", anchor: JSON.stringify(anchor), body, pending: "[]", snapshot: `<!doctype html><p>${body}`, pick_id: pick });
  const firstLive = await multipart("POST", "/api/live/threads", liveForm("First on the live page", "0".repeat(31) + "1"));
  const page = firstLive.json?.page?.artifact_id;
  check(firstLive.status === 201 && page && firstLive.json?.thread?.id, `${mode}: the owner comments on a live page`, { status: firstLive.status, text: firstLive.text.slice(0, 300) });
  const pageState = await owner("GET", `/_worker/threads?artifact=${page}`);
  check(pageState.json?.state === "moved" && pageState.json?.held === true, `${mode}: the live page's threads are held by its shell object`, pageState.text);
  const pick = "0".repeat(31) + "2";
  const secondLive = await multipart("POST", "/api/live/threads", liveForm("Second on the live page", pick));
  const liveTid = secondLive.json?.thread?.id;
  check(secondLive.status === 201 && liveTid && secondLive.json?.page?.artifact_id === page, `${mode}: a comment on the live page whose threads moved is made at its shell object`, { status: secondLive.status, text: secondLive.text.slice(0, 300) });
  const repeated = await multipart("POST", "/api/live/threads", liveForm("Second on the live page", pick));
  check(repeated.status === 200 && repeated.json?.thread?.id === liveTid, `${mode}: the same pick sent again answers the thread it made`, { status: repeated.status, text: repeated.text.slice(0, 300) });
  const liveList = await owner("GET", `/api/artifacts/${page}/threads`);
  const liveBodies = (liveList.json?.threads ?? []).map((t) => t.comments?.[0]?.body);
  check(liveList.status === 200 && liveBodies.length === 2 && liveBodies.includes("Second on the live page"), `${mode}: the live page's threads, each once, read from its shell object`, { status: liveList.status, text: liveList.text.slice(0, 400) });

  // An agent's reply by the owner's token (an API key) as its session:
  // made at the clax's store, read there; a person's comment after it is
  // delivered to the agent once (the instance's delivery index).
  const replied = await send(port, "POST", `/api/artifacts/${c}/threads/${tid}/comments`, { host, authorization: `Bearer ${TOKEN}`, "content-type": "application/json", "x-clax-session": sid }, JSON.stringify({ body: "Made it blue", author_kind: "agent" }));
  check(replied.status === 201 && replied.json?.comment?.author_kind === "agent", `${mode}: an agent's reply by the token reaches the moved thread`, { status: replied.status, text: replied.text.slice(0, 300) });
  const atShell = await ticketed(`/api/artifacts/${c}/threads/${tid}`);
  check(atShell.status === 200 && atShell.headers["x-clax-served-by"] === "shell" && atShell.text.includes("Made it blue"), `${mode}: and the clax's shell object holds it`, { status: atShell.status, by: atShell.headers["x-clax-served-by"], text: atShell.text.slice(0, 300) });
  await handed();
  const after = await ticketedWrite("POST", `/api/artifacts/${c}/threads/${tid}/comments`, JSON.stringify({ body: "And the footer" }));
  check(after.status === 201 && after.headers["x-clax-served-by"] === "shell", `${mode}: a ticketed comment after the agent's reply is made at the shell object`, { status: after.status, by: after.headers["x-clax-served-by"], text: after.text.slice(0, 300) });
  const delivered = await until("the agent is handed the comment after its reply", async () => {
    const got = await handed();
    return got.includes("And the footer") ? got : null;
  });
  check(delivered.filter((b) => b === "And the footer").length === 1, `${mode}: the agent is handed the comment after its reply`, delivered);
  const redelivered = await handed();
  check(!redelivered.includes("And the footer"), `${mode}: and once`, redelivered);

  // A person's thread writes at the shell object, by a ticket they hold:
  // refused once their share is removed, and once they are revoked.
  const invite = await shell(ada, "POST", "/api/people/invites", { name: "Lee" });
  const code = String(invite.json?.invite?.command ?? "").split("/").pop();
  const joined = await shell(null, "POST", `/api/hosted/invites/${code}/accept`, {});
  const lee = setCookie(joined, "clax_session");
  check(joined.status === 200 && lee, `${mode}: Lee joins and holds a session`, { status: joined.status, text: joined.text.slice(0, 300) });
  const leePid = (await shell(lee, "GET", "/api/hosted/me")).json?.person?.public_id;
  const leeShare = async () => {
    const r = await shell(ada, "PUT", `/api/hosted/artifacts/${c}/shares`, { person: leePid, access: "commenter" });
    check(r.status === 200 && r.json?.share?.id, `${mode}: the owner shares ${c} with Lee to comment`, r.text.slice(0, 300));
    return r.json.share.id;
  };
  const leeTicket = async () => {
    const r = await shell(lee, "POST", "/api/hosted/ticket", {});
    check(r.status === 200 && r.json?.ticket, `${mode}: the instance issues Lee a ticket`, { status: r.status, text: r.text.slice(0, 200) });
    return r.json.ticket;
  };
  const leeComment = (ticket, body) =>
    send(port, "POST", `/api/artifacts/${c}/threads/${tid}/comments`, { host, origin, "sec-fetch-site": "same-origin", cookie: `clax_session=${lee}`, "x-clax-ticket": ticket, "content-type": "application/json" }, JSON.stringify({ body }));
  const bodiesNow = async () => (await owner("GET", `/api/artifacts/${c}/threads/${tid}`)).text;
  const shareId = await leeShare();
  const held1 = await leeTicket();
  const leeFirst = await leeComment(held1, "Lee was here");
  check(leeFirst.status === 201 && leeFirst.headers["x-clax-served-by"] === "shell", `${mode}: Lee's ticketed comment is made at the shell object`, { status: leeFirst.status, by: leeFirst.headers["x-clax-served-by"], text: leeFirst.text.slice(0, 300) });
  const unshared = await shell(ada, "DELETE", `/api/hosted/artifacts/${c}/shares/${shareId}`);
  check(unshared.status < 300, `${mode}: the owner removes Lee's share of ${c}`, { status: unshared.status, text: unshared.text.slice(0, 200) });
  const leeUnshared = await until("Lee's ticketed comment is refused once the share is removed", async () => {
    const r = await leeComment(held1, "Lee after the share");
    return r.status >= 400 ? r : null;
  });
  check(leeUnshared.headers["x-clax-served-by"] === "shell" && !(await bodiesNow()).includes("Lee after the share"), `${mode}: a removed share is refused a thread write at the shell object, and nothing is written`, { status: leeUnshared.status, text: leeUnshared.text.slice(0, 200) });
  await leeShare();
  const held2 = await leeTicket();
  const leeAgain = await leeComment(held2, "Lee shared again");
  check(leeAgain.status === 201, `${mode}: shared again, Lee comments`, { status: leeAgain.status, text: leeAgain.text.slice(0, 200) });
  const revoked = await shell(ada, "DELETE", `/api/people/${leePid}`);
  check(revoked.status < 300, `${mode}: the owner revokes Lee`, { status: revoked.status, text: revoked.text.slice(0, 200) });
  const leeRevoked = await until("Lee's ticketed comment is refused once Lee is revoked", async () => {
    const r = await leeComment(held2, "Lee after the revocation");
    return r.status >= 400 ? r : null;
  });
  check(leeRevoked.headers["x-clax-served-by"] === "shell" && !(await bodiesNow()).includes("Lee after the revocation"), `${mode}: a revoked person is refused a thread write at the shell object, and nothing is written`, { status: leeRevoked.status, text: leeRevoked.text.slice(0, 200) });

  // Once the clax is deleted, its shell object holds no thread store.
  const removed = await owner("DELETE", `/api/artifacts/${c}`);
  check(removed.status === 204, `${mode}: the owner deletes ${c}`, { status: removed.status, text: removed.text.slice(0, 200) });
  await until("the deleted clax's shell object holds no thread store", async () => (await owner("GET", `/_worker/threads?artifact=${c}`)).json?.held === false);
  check(true, `${mode}: the deleted clax's shell object holds no thread store`);
}

/** Check 6, last (it leaves the claxen' objects work of their own): an
 * open clax whose copy reached its server before its record moved to its
 * shell object. The server's app object, asking that shell object and
 * finding no record, has the instance move it, and serves the visitor. */
async function unmovedOpen({ mode, port, owner, onSite, counted, publish, siteHost }) {
  const open = await publish("Unmoved log");
  const opened = await owner("PATCH", `/api/artifacts/${open}`, { site_access: "world" });
  check(opened.status === 200, `${mode}: the owner opens ${open}'s site to the world`, opened.text.slice(0, 300));
  const first = await onSite(open, "/", null);
  check(first.status === 200, `${mode}: a visitor reads ${open}'s site`, { status: first.status, text: first.text.slice(0, 200) });
  // The instance's alarm first: its pass over the claxen' records
  // found nothing owed, so it moves none of them again by itself.
  const alarmed = await owner("POST", "/_worker/alarm");
  check(alarmed.status === 200, `${mode}: the instance runs its alarm`, alarmed.text);
  const unmoved = await owner("POST", `/_worker/access?artifact=${open}`);
  check(unmoved.status === 200, `${mode}: ${open}'s record is put back in the instance's rows alone`, unmoved.text);
  const bare = await owner("GET", `/_worker/access?artifact=${open}`).then((r) => r.json);
  check(bare?.instance?.moved === false && bare?.shell === null, `${mode}: ${open}'s shell object holds no record, and the instance has not moved it`, bare);
  const forgot = await send(port, "POST", "/_worker/clax-forget-access", { host: siteHost(open) });
  check(forgot.status === 200, `${mode}: ${open}'s object forgets what its shell object told it`, forgot.text);
  const before = await counted();
  const anon = await onSite(open, "/?unmoved", null, { accept: "text/html", "sec-fetch-mode": "navigate", "sec-fetch-dest": "document" });
  check(anon.status === 200 && anon.text.includes("Unmoved log"), `${mode}: an anonymous page load of ${open}, whose record had not moved, is served`, { status: anon.status, text: anon.text.slice(0, 200) });
  const after = await counted();
  check(after.from_claxen.moves - before.from_claxen.moves === 1, `${mode}: ${open}'s server had the instance move its record`, { before: before.from_claxen, after: after.from_claxen, by: anon.headers["x-clax-served-by"] });
  const moved = await owner("GET", `/_worker/access?artifact=${open}`).then((r) => r.json);
  check(moved?.instance?.moved && moved?.shell?.record?.world === true, `${mode}: ${open}'s record is in its shell object, open to the world`, moved);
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

/** Check 15 (see the top): a site room socket held for its pass's
 * renewal, answered at last, then (a second board) refused. */
async function heldRoom({ mode, port, shell, owner, ada, samPid, siteHost, framed, onSite }) {
  for (const refused of [false, true]) {
    const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Slack water", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Slack water</h1>", encoding: "utf8" } } });
    check(made.status === 201, `${mode}: the owner publishes a page declaring room, to hold a socket on`, made.text.slice(0, 300));
    const aid = made.json.artifact.id;
    const shared = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/shares`, { person: samPid, access: "viewer" });
    check(shared.status === 200, `${mode}: the owner shares ${aid} with Sam`, shared.text.slice(0, 300));
    const gate = (body) => send(port, body ? "POST" : "GET", "/_worker/clax-renewals", { host: siteHost(aid) }, body);
    const open = async (peer) => {
      const { site } = await framed(ada, aid);
      check(site, `${mode}: the owner's pass is set on ${aid}'s site`);
      const ws = roomSocket(`ws://${siteHost(aid)}/_clax/api/room?peer=${peer}`, { origin: `http://${siteHost(aid)}`, cookie: `clax_site=${site}` });
      await until(`${peer} is welcomed`, async () => {
        if (ws.closed()) throw new Error(`closed: ${JSON.stringify(ws.closed())}`);
        return ws.frames.find((f) => f.t === "welcome");
      });
      return ws;
    };
    const msg = (ws, topic) => ws.frames.some((f) => f.t === "msg" && f.msg?.topic === topic);
    const acked = (ws, id) => ws.frames.some((f) => f.t === "ack" && f.id === id);
    const stashed = async (needle) => (await onSite(aid, `/_worker/clax-storage?needle=${needle}`, null)).json?.holds === true;
    const held = await open("000000000000000h");
    // Renewals go unanswered; removing Sam's share raises the generation,
    // past which the socket's pass asks to be renewed.
    check((await gate("unanswered")).status === 200, `${mode}: ${aid}'s renewals are held back`);
    const removed = await shell(ada, "DELETE", `/api/hosted/artifacts/${aid}/shares/${shared.json.share.id}`);
    check(removed.status === 200, `${mode}: the owner removes Sam's share of ${aid}`, removed.text.slice(0, 300));
    const seen = await until("the owner's socket is held", async () => {
      const g = (await gate()).json;
      return g?.held_sockets === 1 && g;
    });
    check(seen.held > 0, `${mode}: the socket's check asked for a renewal, and holds it unanswered`, seen);
    // A socket on a pass of the new generation is not held.
    const other = await open("000000000000000o");
    held.send({ t: "emit", room: null, topic: "from-held", data: {}, id: 1 });
    await until("what the held socket's page sent waits in its object's storage", () => stashed("from-held"));
    other.send({ t: "emit", room: null, topic: "from-other", data: {}, id: 2 });
    await until("the other socket's emit is acked", async () => acked(other, 2));
    check(!msg(other, "from-held") && !acked(held, 1) && !msg(held, "from-other"), `${mode}: a held socket's page sent reaches no one, and it is sent nothing`, { held: held.frames, other: other.frames });
    check(!held.closed(), `${mode}: the held socket stays open`, held.closed());
    // The renewal is answered (or refused) at the socket's next check:
    // its object's alarm.
    check((await gate(refused ? "refused" : "answered")).status === 200, `${mode}: ${aid}'s renewals are ${refused ? "refused" : "answered"}`);
    const alarmed = await send(port, "POST", "/_worker/clax-alarm", { host: siteHost(aid) });
    check(alarmed.status === 200, `${mode}: ${aid}'s object runs its alarm`, alarmed.status);
    if (refused) {
      const closed = await until("the refused socket closes", async () => held.closed());
      check(closed.code === 4403, `${mode}: a held socket whose renewal is refused closes 4403`, closed);
      other.send({ t: "emit", room: null, topic: "probe", data: {}, id: 3 });
      await until("the other socket's probe is acked", async () => acked(other, 3));
      check(!msg(other, "from-held"), `${mode}: what a refused socket's page sent reaches no one`, other.frames);
    } else {
      await until("the held socket's emit is acked once it stays", async () => acked(held, 1) && msg(held, "from-other"));
      await until("the other socket hears what the held one sent", async () => msg(other, "from-held"));
      check(true, `${mode}: once its renewal is answered a held socket takes what waited for it, and what it sent arrives`);
    }
    check(!(await stashed("from-held")), `${mode}: nothing its page sent is kept once it ${refused ? "closed" : "stays"}`);
    check((await gate()).json?.held_sockets === 0, `${mode}: no socket of ${aid} is held`);
    await gate("answered");
    held.close();
    other.close();
  }
}

/** Part of check 7: the app host's room and the site's are one hub. */
async function oneRoom({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, framed, counted }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide board", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Tide board</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring room`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const { minted, site: mine } = await framed(ada, aid);
  check(mine, `${mode}: the owner's pass is set on the board's site`, minted.text.slice(0, 200));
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
async function racingChanges({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, issued, framed, onSite }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Tide race", capabilities: { room: {} }, files: { "index.html": { content: "<h1>Tide race</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring room, to change twice at once`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const link = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: "viewer" });
  check(link.status === 200, `${mode}: the owner shares ${aid} by link`, link.text.slice(0, 300));
  const { secret, state } = await issued(aid);
  const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(aid))}&next=%2F&state=${state}`, { host });
  const viewer = (await redeem(aid, signin.headers.location ?? "", secret)).site;
  check(viewer && (await onSite(aid, "/", viewer)).status === 200, `${mode}: a link viewer reads ${aid}'s site`, { status: signin.status });
  const { minted, site: mine } = await framed(ada, aid);
  check(mine, `${mode}: the owner's pass is set on ${aid}'s site`, minted.text.slice(0, 200));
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
async function linkOffWhilePublishing({ mode, port, owner, shell, ada, siteHost, redeem, issued, framed, onSite }) {
  const ROUNDS = 12;
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Neap", files: { "index.html": { content: "<h1>Neap 1</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page to turn its link off while publishing`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  let refusedEvery = true;
  const seen = [];
  for (let n = 1; n <= ROUNDS; n++) {
    const on = await shell(ada, "PUT", `/api/hosted/artifacts/${aid}/link`, { access: "viewer" });
    const { secret, state } = await issued(aid);
    const signin = await send(port, "GET", `/site-signin?host=${encodeURIComponent(siteHost(aid))}&next=%2F&state=${state}`, { host: `localhost:${port}` });
    const viewer = (await redeem(aid, signin.headers.location ?? "", secret)).site;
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

async function complete({ mode, want, port, host, origin, owner, shell, ada, siteHost, redeem, framed, counted }) {
  const made = await owner("POST", "/api/artifacts", { contract: "clax@1.0", title: "Ledger", capabilities: { db: {} }, files: { "index.html": { content: "<h1>Ledger</h1>", encoding: "utf8" } } });
  check(made.status === 201, `${mode}: the owner publishes a page declaring db`, made.text.slice(0, 300));
  const aid = made.json.artifact.id;
  const site = `http://${siteHost(aid)}`;
  const { minted, site: mine } = await framed(ada, aid);
  check(minted.status === 200 && minted.json?.code, `${mode}: the owner's shell gets a code for a pass for the Ledger`, minted.text.slice(0, 300));
  check(mine, `${mode}: the owner's pass is set on the Ledger's site`, mine);
  // A page's own calls on its site, from its origin.
  const page = (method, path, body, type = "application/json") =>
    send(port, method, path, { host: siteHost(aid), origin: site, cookie: `clax_site=${mine}`, ...(body === undefined ? {} : { "content-type": type }), "user-agent": "Mozilla/5.0 (X11; Linux x86_64; rv:127.0) Gecko/20100101 Firefox/127.0" }, body);
  // A document write whose notice reached the instance leaves the clax's
  // alarm unset (before any draft, which the alarm ends when idle).
  {
    const probe = async () => (await send(port, "GET", "/_worker/clax-storage", { host: siteHost(aid) })).json;
    const base = await counted();
    const alarmBefore = await probe();
    const w0 = await page("PUT", "/_clax/api/docs/notes/n0", JSON.stringify({ data: { t: 0 } }));
    check(w0.status === 200, `${mode}: the page writes a first document`, { status: w0.status, text: w0.text.slice(0, 200) });
    await until("the instance is told of the first document write", async () => (await counted()).from_claxen.docs - base.from_claxen.docs >= 1);
    const alarmAfter = await probe();
    check(alarmBefore?.alarm === false && alarmAfter?.alarm === false, `${mode}: a document write whose notice was delivered leaves the clax's alarm unset`, { alarmBefore, alarmAfter });
  }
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
  check(draftFile.status === 200 && draftFile.text.includes("Ledger, drafted") && draftFile.headers["x-clax-served-by"] === want, `${mode}: the draft is served on the site by the ${want}`, { status: draftFile.status, by: draftFile.headers["x-clax-served-by"], text: draftFile.text.slice(0, 200) });
  // With the owner's token beside the site session, as main served it.
  const ownersDraft = await send(port, "GET", `/_clax/draft/${d.agent}/${d.token}/`, { host: siteHost(aid), cookie: `clax_site=${mine}`, authorization: `Bearer ${TOKEN}` });
  check(ownersDraft.status === 200 && ownersDraft.text.includes("Ledger, drafted"), `${mode}: the draft is served on the site to the owner's token`, { status: ownersDraft.status, text: ownersDraft.text.slice(0, 200) });
  const artifact = await page("GET", "/_clax/api/artifact");
  check(artifact.status === 200 && artifact.json?.artifact?.id === aid, `${mode}: the page reads its artifact on its site, from the instance`, { status: artifact.status, text: artifact.text.slice(0, 300) });
  // The site requests are done: what reached the instance meanwhile, once
  // the document write's tell, sent after its answer left, has arrived.
  await until("the instance is told of the page's document write", async () => (await counted()).from_claxen.docs - before.from_claxen.docs >= 1);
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

  // The page's document is in the Ledger's own object, which served the
  // write: not in the instance's database, nor in a documents object of
  // its own. The instance's API writes there too, and the site reads it.
  const where = await owner("GET", `/_worker/app-data?artifact=${aid}&path=notes/n1`);
  check(
    where.status === 200 && where.json?.moved === "moved" && where.json?.object_store === true && where.json?.object_doc?.data?.t === 1 && where.json?.instance_docs === 0 && where.json?.old_store === false,
    `${mode}: the page's document is in the Ledger's own object, and nowhere else`,
    where.json ?? where.text.slice(0, 300),
  );
  const pinned = await owner("PUT", `/api/artifacts/${aid}/docs/notes/n1`, { data: { t: 2 }, if_version: read.json.doc.version });
  check(pinned.status === 200 && pinned.json?.doc?.version > read.json.doc.version, `${mode}: the instance's API writes the document there, pinned to the version the site read`, pinned.text.slice(0, 300));
  const stale = await owner("PUT", `/api/artifacts/${aid}/docs/notes/n1`, { data: { t: 3 }, if_version: read.json.doc.version });
  check(stale.status === 409, `${mode}: a write pinned to the old version is refused`, { status: stale.status, text: stale.text.slice(0, 200) });
  const reread = await page("GET", "/_clax/api/docs/notes/n1");
  check(reread.status === 200 && reread.json?.doc?.data?.t === 2, `${mode}: the site reads the instance's write`, reread.text.slice(0, 200));

  const audit = await shell(ada, "GET", `/api/audit?artifact=${aid}&limit=100`);
  const records = audit.json?.events ?? [];
  check(audit.status === 200 && JSON.stringify(records).includes("doc.write"), `${mode}: the instance's history holds the page's document write`, audit.text.slice(0, 400));
  const assets = await owner("GET", `/api/artifacts/${aid}/assets`);
  check(assets.status === 200 && !assets.json?.assets?.some((x) => x.id === asset), `${mode}: the instance holds the asset's deletion`, assets.text.slice(0, 300));
  {
    const delta = (to, k) => (to.from_claxen?.[k] ?? 0) - (before.from_claxen?.[k] ?? 0);
    const requests = mid.requests - before.requests;
    check(delta(mid, "handed") === 3, "per clax: the asset upload, its deletion and the owner's page's read of its artifact are the site requests handed to the instance", { before, mid });
    check(delta(mid, "drafts") === 0, "per clax: the draft's file (twice) is the object's own, from the draft the instance sent it, which it never asked for", { before, mid });
    check(delta(mid, "docs") === 1, "per clax: the document write tells the instance once", { before, mid });
    check(
      requests === delta(mid, "handed") + delta(mid, "docs") + delta(mid, "views") + delta(mid, "drafts"),
      "per clax: no other site request reached the instance (thirteen site requests, four calls)",
      { requests, before, mid },
    );
    check(delta(after, "views") === 1, "per clax: the view reached the instance in one batch from the clax's alarm, and the next alarm sent none", { before, after });
    await oneRoom({ mode, port, host, origin, owner, shell, ada, siteHost, redeem, framed, counted });
  }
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
