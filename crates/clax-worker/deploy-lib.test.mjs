// Tests of deploy.mjs's decisions (deploy-lib.mjs).
//
//   node --test crates/clax-worker/deploy-lib.test.mjs
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { test } from "node:test";
import {
  PREVIEW_BUCKET,
  SMOKE_CANNOT,
  buildId,
  builtCommitOf,
  builtFromRefusal,
  checkCiOptions,
  checkStaging,
  ciSecretsRefusal,
  doneText,
  envOf,
  healthOf,
  kekPlan,
  maskTokens,
  partialTriggerUpdate,
  prodTipOf,
  productionGate,
  reelVars,
  previewVars,
  secretsToMake,
  stripeStagingPlan,
  siteZoneOf,
  smokeCannot,
  smokeCredential,
  tailErrors,
  versionIdOf,
  wildcardRecordOf,
  wranglerError,
} from "./deploy-lib.mjs";
import { liveBuildOf } from "./deploy-lib.mjs";

// What `wrangler deploy` printed when the custom-domains call failed after
// the upload (Cloudflare API code 10013); running it again succeeded.
const PARTIAL = `Total Upload: 31456.12 KiB / gzip: 7801.55 KiB
Worker Startup Time: 412 ms
Uploaded clax (21.37 sec)

✘ [ERROR] A request to the Cloudflare API (/accounts/0123456789abcdef0123456789abcdef/workers/scripts/clax/domains/records) failed.

  Trigger configuration for "clax" was only partially updated [code: 10013]

  If you think this is a bug, please open an issue at:
  https://github.com/cloudflare/workers-sdk/issues/new/choose
`;

test("the real partial trigger update is retried", () => {
  assert.equal(partialTriggerUpdate(PARTIAL), true);
});

test("the trigger line alone, in any case, is retried", () => {
  assert.equal(partialTriggerUpdate('Trigger configuration for "clax" was only partially updated'), true);
  assert.equal(partialTriggerUpdate('TRIGGER CONFIGURATION for "my-worker" was only PARTIALLY UPDATED'), true);
});

test("a custom domain left partially updated is retried", () => {
  assert.equal(partialTriggerUpdate("✘ [ERROR] Custom domains for clax were only partially updated [code: 10013]"), true);
});

test("other failures are not retried", () => {
  for (const text of [
    "",
    undefined,
    "✘ [ERROR] A request to the Cloudflare API (/accounts/x/workers/scripts/clax) failed.\n\n  Authentication error [code: 10000]",
    "✘ [ERROR] Your Worker exceeded the size limit of 10 MiB. [code: 10027]",
    "✘ [ERROR] Could not resolve \"build/index.js\"",
    // The code without the partial update is some other failure.
    "✘ [ERROR] A request to the Cloudflare API (/accounts/x/workers/scripts/clax/domains/records) failed.\n\n  Hostname already has a custom domain [code: 10013]",
    // A partial update of something that is not a trigger.
    "the upload was only partially updated",
  ]) {
    assert.equal(partialTriggerUpdate(text), false, String(text));
  }
});

test("a build ID names the commit, the time and the random part", () => {
  const at = new Date("2026-10-23T10:15:00.123Z");
  assert.equal(buildId("0a2f4805a1b2c3d4e5f6", at, "9f86d081"), "0a2f4805a1b2-20261023T101500Z-9f86d081");
  assert.equal(buildId("", at, "9f86d081"), "20261023T101500Z-9f86d081");
});

test("the wait is done only when /healthz names the build just uploaded", () => {
  const want = "0a2f4805a1b2-20261023T101500Z-9f86d081";
  assert.deepEqual(healthOf(JSON.stringify({ version: "0.6.0", pid: null, started_at: "t", commit: "0a2f4805a1b2", build: want }), want), { done: true, kek: undefined });
  // Whether the instance has its CLAX_KEK, as /healthz says.
  for (const kek of [true, false]) {
    assert.deepEqual(healthOf(JSON.stringify({ version: "0.6.0", build: want, kek }), want), { done: true, kek });
  }
});

test("--unless-live takes only a /healthz naming the whole commit and a build", () => {
  const commit = "97f93b34034a55e9b04a24f7f0bd0a59d32058f6";
  const build = "97f93b34034a-20261110T152837Z-2f4d2626";
  assert.deepEqual(liveBuildOf(JSON.stringify({ build, commit, kek: true, version: "0.7.0" }), commit), { build });
  // Another commit, a prefix of this one, no build, no commit to compare, not JSON.
  assert.equal(liveBuildOf(JSON.stringify({ build, commit: "f57ec462bb3b".padEnd(40, "0") }), commit), null);
  assert.equal(liveBuildOf(JSON.stringify({ build, commit: commit.slice(0, 12) }), commit), null);
  assert.equal(liveBuildOf(JSON.stringify({ commit }), commit), null);
  assert.equal(liveBuildOf(JSON.stringify({ build, commit: "" }), ""), null);
  assert.equal(liveBuildOf("", commit), null);
  assert.equal(liveBuildOf("<html>", commit), null);
});

test("CLAX_KEK: the Worker's is kept; one without gets the key given; only a preview's may be new", () => {
  const given = "ab".repeat(32);
  const kept = kekPlan({ have: ["CLAX_KEK"], given: null });
  assert.equal(kept.upload, null);
  assert.equal(kept.error, null);
  assert.match(kept.say, /kept \(never rotated\)$/);
  // A key given to a Worker that has one is never uploaded over it.
  const over = kekPlan({ have: ["CLAX_KEK"], given });
  assert.equal(over.upload, null);
  assert.match(over.say, /not uploaded \(compare fingerprints/);
  assert.doesNotMatch(over.say, new RegExp(given));
  // A Worker without one gets the key given, never shown.
  const put = kekPlan({ have: [], given: `${given}\n` });
  assert.equal(put.upload, given);
  assert.doesNotMatch(put.say, new RegExp(given));
  assert.equal(kekPlan({ have: [], given, dryRun: true }).upload, null, "a dry run uploads nothing");
  // A preview's may be new: kept nowhere else.
  const fresh = kekPlan({ have: [], given: null, ephemeral: true });
  assert.match(fresh.upload, /^[0-9a-f]{64}$/);
  assert.doesNotMatch(fresh.say, new RegExp(fresh.upload));
  assert.equal(kekPlan({ have: [], given: null, ephemeral: true, dryRun: true }).upload, null);
  // dev's or prod's without one, and none given: refused, naming its backup.
  for (const dryRun of [false, true]) {
    const refused = kekPlan({ have: [], given: null, dryRun });
    assert.equal(refused.upload, null);
    assert.match(refused.error, /no CLAX_KEK and none was given: .*from its backup/);
  }
  // A key given that is not one is refused, whatever the Worker has.
  for (const have of [[], ["CLAX_KEK"], null]) {
    assert.match(kekPlan({ have, given: "not-a-key" }).error, /not 64 hex digits/);
  }
  // Without a login nothing is known: nothing is uploaded or refused.
  assert.deepEqual(kekPlan({ have: null, given: null }).upload, null);
  assert.equal(kekPlan({ have: null, given: null }).error, null);
});

test("an instance from before the deploy, of the same version, is waited past", () => {
  const want = "0a2f4805a1b2-20261023T101500Z-9f86d081";
  // What answered after the real deploy: the version alone, no build.
  const before = healthOf(JSON.stringify({ version: "0.6.0", pid: null, started_at: "2026-10-22T09:00:00Z" }), want);
  assert.equal(before.done, undefined);
  assert.match(before.waiting, /before this deploy.*reports none.*waiting for build 0a2f4805a1b2-20261023T101500Z-9f86d081/);
  const older = healthOf(JSON.stringify({ version: "0.6.0", build: "0a2f4805a1b2-20261023T090000Z-00000000" }), want);
  assert.match(older.waiting, /build 0a2f4805a1b2-20261023T090000Z-00000000/);
  assert.match(healthOf("ok", want).waiting, /not its JSON/);
});

const TIP = "0a2f4805a1b2c3d4e5f60718293a4b5c6d7e8f90";
const OTHER = "1111111111111111111111111111111111111111";

test("prod's tip is read from git ls-remote's line for refs/heads/prod alone", () => {
  assert.equal(prodTipOf(`${TIP}\trefs/heads/prod\n`), TIP);
  assert.equal(prodTipOf(`${OTHER}\trefs/heads/production\n${TIP}\trefs/heads/prod\n`), TIP);
  for (const out of ["", undefined, `${OTHER}\trefs/heads/main\n`, "fatal: 'origin' does not appear to be a git repository\n"]) {
    assert.equal(prodTipOf(out), null, String(out));
  }
});

test("a deploy not of the production instance is not checked, and --from-laptop needs --production", () => {
  assert.deepEqual(productionGate({ production: false }), { ok: true, say: null });
  assert.match(productionGate({ production: false, fromLaptop: true }).refuse, /--from-laptop goes with --production/);
});

test("production deploys from GitHub Actions at a clean checkout of prod's tip", () => {
  const g = productionGate({ production: true, githubActions: true, clean: true, head: TIP, prodTip: TIP });
  assert.equal(g.ok, true);
  assert.match(g.say, /prod tip 0a2f4805a1b2, clean, in GitHub Actions/);
});

test("production off GitHub Actions is refused unless --from-laptop", () => {
  const off = productionGate({ production: true, githubActions: false, clean: true, head: TIP, prodTip: TIP });
  assert.match(off.refuse, /run from GitHub Actions on pushes to prod \(docs\/prod\.md\); --from-laptop/);
  const laptop = productionGate({ production: true, fromLaptop: true, githubActions: false, clean: true, head: TIP, prodTip: TIP });
  assert.equal(laptop.ok, true);
  assert.match(laptop.say, /from a laptop \(--from-laptop\)/);
});

test("--from-laptop lifts only the Actions requirement: a dirty checkout or another commit is refused", () => {
  for (const [facts, why] of [
    [{ clean: false, head: TIP, prodTip: TIP }, /the checkout has changes/],
    [{ clean: true, head: OTHER, prodTip: TIP }, /HEAD is 111111111111, not origin's prod tip 0a2f4805a1b2/],
    [{ clean: true, head: TIP, prodTip: null }, /origin has no branch prod/],
  ]) {
    for (const githubActions of [true, false]) {
      const g = productionGate({ production: true, fromLaptop: true, githubActions, ...facts });
      assert.equal(g.ok, undefined);
      assert.match(g.refuse, why);
    }
  }
});

test("a production dry run is never refused, and says what a deploy would refuse", () => {
  const g = productionGate({ production: true, githubActions: false, clean: false, head: OTHER, prodTip: TIP, dryRun: true });
  assert.equal(g.ok, true);
  assert.match(g.say, /a deploy would refuse: .*GitHub Actions.*changes.*not origin's prod tip/);
});

const CI = { public: "clax.example.com", "site-domain": "example.run", store: "artifacts", storeGiven: true, legal: "bundled", account: "abc" };

test("--ci takes every setting as a flag", () => {
  assert.doesNotThrow(() => checkCiOptions(CI));
  assert.doesNotThrow(() => checkCiOptions({ ...CI, public: undefined, zone: "example.com" }));
  assert.doesNotThrow(() => checkCiOptions({ ...CI, account: undefined }, { CLOUDFLARE_ACCOUNT_ID: "abc" }));
  assert.doesNotThrow(() => checkCiOptions({ ...CI, legal: undefined, "terms-url": "https://t", "privacy-url": "https://p", "legal-version": "1" }));
  assert.doesNotThrow(() => checkCiOptions({ ...CI, "github-client-id": "Iv1", "owner-github": "someone" }));
});

test("--ci names each missing flag at once, the store's default included", () => {
  // What parseArgs gives with no flags: the store defaulted, not given.
  assert.throws(() => checkCiOptions({ store: "artifacts", storeGiven: false }), (e) => {
    for (const f of ["--public <host>", "--site-domain <domain>", "--store artifacts|memory", "--legal bundled", "--account <ID> (or CLOUDFLARE_ACCOUNT_ID)"]) {
      assert.ok(e.message.includes(f), `${f} in ${e.message}`);
    }
    return true;
  });
  assert.throws(() => checkCiOptions({ ...CI, "github-client-id": "Iv1" }), /--owner-github <login> \(with --github-client-id\)/);
});

test("--ci refuses what needs a person: new secrets and the diagnostics", () => {
  assert.throws(() => checkCiOptions({ ...CI, rotate: true }), /--ci takes no --rotate-secrets/);
  assert.throws(() => checkCiOptions({ ...CI, diag: true }), /--ci takes no --diag/);
});

const ALL = ["SETUP_SECRET", "CLAX_TOKEN", "CLAX_KEK"];

test("--ci deploys a Worker set up from a laptop, keeping its secrets", () => {
  assert.equal(ciSecretsRefusal(ALL, {}), null);
  assert.equal(ciSecretsRefusal([...ALL, "GITHUB_CLIENT_SECRET"], { githubClientId: "Iv1" }), null);
  assert.equal(ciSecretsRefusal(ALL, { githubClientId: "Iv1", githubSecretGiven: true }), null);
});

test("--ci refuses a first deploy: the Worker lacks a secret, or the list failed", () => {
  assert.match(ciSecretsRefusal([], {}), /no SETUP_SECRET, CLAX_TOKEN, CLAX_KEK .*runs from a laptop/);
  assert.match(ciSecretsRefusal(["SETUP_SECRET", "CLAX_TOKEN"], {}), /no CLAX_KEK/);
});

const SK = "sk_test_abc";
const WH = "whsec_abc";

test("staging sells test credits when given a test key and a webhook secret", () => {
  for (const key of [SK, "rk_test_abc"]) {
    const p = stripeStagingPlan({ staging: true, key, webhook: WH });
    assert.equal(p.error, null);
    assert.deepEqual(p.secrets, { STRIPE_TEST_KEY: key, STRIPE_WEBHOOK_SECRET: WH });
    assert.equal(JSON.parse(p.vars.CLAX_BOT_PAYMENTS).provider, "stripe_test");
  }
});

test("staging stays off when neither Stripe secret is given", () => {
  for (const given of [{}, { key: "", webhook: "  " }]) {
    assert.deepEqual(stripeStagingPlan({ staging: true, ...given }), { error: null, secrets: {}, vars: {} });
  }
});

test("staging refuses a key that is not a test key", () => {
  for (const key of ["sk_live_abc", "rk_live_abc", "pk_test_abc", "whsec_abc"]) {
    const p = stripeStagingPlan({ staging: true, key, webhook: WH });
    assert.match(p.error, /not a Stripe test key/);
    assert.deepEqual(p.secrets, {});
    assert.deepEqual(p.vars, {});
    assert.ok(!p.error.includes(key), "never prints the key");
  }
});

test("staging refuses a secret that is not a webhook signing secret", () => {
  assert.match(stripeStagingPlan({ staging: true, key: SK, webhook: "sk_test_abc" }).error, /must start with whsec_/);
});

test("staging refuses one Stripe secret without the other", () => {
  assert.match(stripeStagingPlan({ staging: true, key: SK }).error, /need both .* only STRIPE_TEST_KEY/);
  assert.match(stripeStagingPlan({ staging: true, webhook: WH }).error, /only STRIPE_WEBHOOK_SECRET/);
});

test("prod and previews never take the Stripe secrets", () => {
  assert.deepEqual(stripeStagingPlan({ staging: false, key: SK, webhook: WH }), { error: null, secrets: {}, vars: {} });
  assert.deepEqual(stripeStagingPlan({ key: "sk_live_x", webhook: "x" }), { error: null, secrets: {}, vars: {} });
});

test("--ci refuses to turn GitHub sign-in off, or to leave it without its secret", () => {
  assert.match(ciSecretsRefusal([...ALL, "GITHUB_CLIENT_SECRET"], {}), /would turn GitHub sign-in off/);
  assert.match(ciSecretsRefusal(ALL, { githubClientId: "Iv1" }), /neither the Worker nor GITHUB_CLIENT_SECRET/);
});

test("prod keeps clax.dev's names, and dev has a bucket, queue and namespace of its own", () => {
  const prod = { env: "prod", worker: "clax", bucket: "clax-assets", queue: "clax-artifacts-events", namespace: "clax", ephemeral: false };
  assert.deepEqual(envOf(), prod);
  assert.deepEqual(envOf("prod"), prod);
  assert.deepEqual(envOf("dev"), { env: "dev", worker: "clax-dev", bucket: "clax-assets-dev", queue: "clax-artifacts-events-dev", namespace: "clax-dev", ephemeral: false });
});

test("a preview is its own Worker, with a queue and namespace of its own, on the shared preview bucket", () => {
  assert.deepEqual(envOf("pr-12"), {
    env: "pr-12",
    worker: "clax-pr-12",
    bucket: PREVIEW_BUCKET,
    queue: "clax-artifacts-events-pr-12",
    namespace: "clax-pr-12",
    ephemeral: true,
  });
  assert.equal(envOf("x").worker, "clax-x");
  const longest = envOf("a".repeat(40));
  assert.equal(longest.worker, `clax-${"a".repeat(40)}`);
  // Cloudflare takes queue names of at most 63 characters.
  assert.ok(longest.queue.length <= 63, longest.queue);
  for (const bad of ["", "PR-12", "pr_12", "-pr", "pr-", "pr.12", "a".repeat(41), "pr 12"]) {
    assert.throws(() => envOf(bad), /--env takes prod, dev or a preview's name/, JSON.stringify(bad));
  }
});

test("the site route's zone is the site domain, or a zone it is under", () => {
  assert.equal(siteZoneOf("example.run"), "example.run");
  assert.equal(siteZoneOf("example.run", ""), "example.run");
  assert.equal(siteZoneOf("pr-12.preview.run", "preview.run"), "preview.run");
  assert.equal(siteZoneOf("pr-12.preview.run", "Preview.run."), "preview.run");
  assert.equal(siteZoneOf("preview.run", "preview.run"), "preview.run");
  assert.throws(() => siteZoneOf("pr-12.preview.run", "other.run"), /not in the zone other\.run/);
  assert.throws(() => siteZoneOf("pr-12.xpreview.run", "preview.run"), /not in the zone/);
  assert.equal(wildcardRecordOf("example.run", "example.run"), null);
  assert.equal(wildcardRecordOf("pr-12.preview.run", "preview.run"), "*.pr-12.preview.run");
});

test("a preview's --ci deploy needs GitHub sign-in, and no --store", () => {
  const preview = { ...CI, store: "artifacts", storeGiven: false, ephemeral: true, "github-client-id": "Iv1", "owner-github": "someone" };
  assert.doesNotThrow(() => checkCiOptions(preview));
  assert.throws(() => checkCiOptions({ ...preview, "github-client-id": undefined, "owner-github": undefined }), /--github-client-id <ID> \(a preview's only sign-in is GitHub's\)/);
});

test("a preview's first --ci deploy makes no first-time secrets, and still needs GitHub's", () => {
  const e = { ephemeral: true };
  assert.equal(ciSecretsRefusal([], { ...e, githubClientId: "Iv1", githubSecretGiven: true }), null);
  assert.equal(ciSecretsRefusal(["CLAX_KEK", "GITHUB_CLIENT_SECRET"], { ...e, githubClientId: "Iv1" }), null);
  assert.match(ciSecretsRefusal([], { ...e, githubClientId: "Iv1" }), /neither the Worker nor GITHUB_CLIENT_SECRET/);
  assert.match(ciSecretsRefusal(["GITHUB_CLIENT_SECRET"], e), /would turn GitHub sign-in off/);
});

test("staging is a pull request's environment, deployed by CI, and not production", () => {
  const s = { staging: true, production: false, env: "pr-12", ci: true };
  assert.doesNotThrow(() => checkStaging(s));
  assert.doesNotThrow(() => checkStaging({ staging: false, production: true, env: "prod", ci: true }));
  assert.throws(() => checkStaging({ ...s, production: true }), /--staging is not --production/);
  for (const env of ["prod", "dev", "pr-0", "pr-12a", "feature", undefined]) {
    assert.throws(() => checkStaging({ ...s, env }), /--staging takes --env pr-<N>/, String(env));
  }
  assert.throws(() => checkStaging({ ...s, ci: false }), /--staging goes with --ci/);
});

test("staging gets a new owner token on every deploy and no setup secret; a preview from CI gets neither", () => {
  const all = ["SETUP_SECRET", "CLAX_TOKEN", "CLAX_KEK"];
  assert.deepEqual(secretsToMake({ have: [], ci: true, ephemeral: true, staging: true }), ["CLAX_TOKEN"]);
  assert.deepEqual(secretsToMake({ have: all, ci: true, ephemeral: true, staging: true }), ["CLAX_TOKEN"]);
  assert.deepEqual(secretsToMake({ have: [], ci: true, ephemeral: true }), []);
  assert.deepEqual(secretsToMake({ have: [], ci: false, ephemeral: false }), ["SETUP_SECRET", "CLAX_TOKEN"]);
  assert.deepEqual(secretsToMake({ have: all, ci: true, ephemeral: false }), []);
  assert.deepEqual(secretsToMake({ have: all, ci: false, ephemeral: false, rotate: true }), ["SETUP_SECRET", "CLAX_TOKEN"]);
});

const DONE = { pub: "clax.example.com", name: "clax", diag: false, record: "/r/clax.example.com.json", smoke: "node smoke-remote.mjs --deploy /r/clax.example.com.json" };
const FIRST_TIME = [/Shown once/, /Setup: +https:\/\/clax\.example\.com\/setup/, /Next:/, /Smoke the platform first/];

test("the first deploy prints its secrets once and the setup steps", () => {
  const t = doneText({ ...DONE, generated: { SETUP_SECRET: "s3cret", CLAX_TOKEN: "t0ken", CLAX_KEK: "kek-never-shown" } });
  for (const re of FIRST_TIME) assert.match(t, re);
  assert.match(t, /SETUP_SECRET {2}s3cret/);
  assert.match(t, /CLAX_TOKEN {4}t0ken/);
  assert.doesNotMatch(t, /kek-never-shown/);
  assert.match(t, /Record: +\/r\/clax\.example\.com\.json/);
});

test("a redeploy prints no first-time setup text, whatever else it uploaded", () => {
  for (const generated of [null, undefined, {}, { GITHUB_CLIENT_SECRET: "gh" }, { CLAX_KEK: "k" }]) {
    const t = doneText({ ...DONE, generated });
    for (const re of FIRST_TIME) assert.doesNotMatch(t, re, JSON.stringify(generated));
    assert.match(t, /Record: +\/r\/clax\.example\.com\.json/);
    assert.match(t, /Logs: +npx wrangler tail clax/);
    // Its backup is its operator's, never a file the deploy keeps.
    assert.doesNotMatch(t, /CLAX_KEK|\.kek/);
  }
});

test("a CI deploy prints no secret it generated: its log may be public", () => {
  const t = doneText({ ...DONE, ci: true, generated: { CLAX_TOKEN: "t0ken", SETUP_SECRET: "s3cret" } });
  assert.doesNotMatch(t, /t0ken|s3cret|Shown once/);
  assert.match(t, /Record: +\/r\/clax\.example\.com\.json/);
});

test("the smoke's credential: a session, then an agent token, then setup, then the owner token", () => {
  assert.equal(smokeCredential({ session: "s", agent: "cxa_a", setupOpen: true, secret: "x", token: "t" }), "session");
  assert.equal(smokeCredential({ agent: "cxa_a", setupOpen: true, secret: "x", token: "t" }), "agent");
  assert.equal(smokeCredential({ setupOpen: true, secret: "x", token: "t" }), "setup");
  assert.equal(smokeCredential({ setupOpen: true, token: "t" }), "token");
  assert.equal(smokeCredential({ setupOpen: false, secret: "x", token: "t" }), "token");
  // No credential at all fails the smoke.
  assert.equal(smokeCredential({ setupOpen: false, secret: "x" }), null);
  assert.equal(smokeCredential({}), null);
});

test("an agent token skips only what its person alone can do, each with a reason", () => {
  for (const name of [
    "diagnostics: env",
    "agent token",
    "web UI: the shell's pages",
    "site: /site-signin, then /_clax/session (SameSite=Lax)",
    "site: open to the world, then private again",
    "live: a comment on the WebSocket stream",
  ]) {
    assert.ok(smokeCannot("agent", name), name);
  }
  for (const name of ["health", "mcp: initialize and tools/list", "publish v1 (mcp)", "fork", "site host: health", "site: a private site refused without a session", "git clone", "git push", "the push becomes a version"]) {
    assert.equal(smokeCannot("agent", name), null, name);
  }
  for (const why of Object.values(SMOKE_CANNOT.agent)) assert.ok(why.length > 20);
});

test("the owner token skips only what a browser session alone can do; a session and setup skip nothing", () => {
  assert.deepEqual(Object.keys(SMOKE_CANNOT.token).sort(), ["agent token", "site: /site-signin, then /_clax/session (SameSite=Lax)", "site: two db artifacts kept apart"]);
  assert.equal(smokeCannot("token", "diagnostics: env"), null);
  for (const as of ["session", "setup", "", null]) assert.equal(smokeCannot(as, "agent token"), null);
});

// What `wrangler deploy` printed after a deploy that went through.
const DEPLOYED = `Total Upload: 31456.12 KiB / gzip: 7801.55 KiB
Worker Startup Time: 412 ms
Uploaded clax (21.37 sec)
Deployed clax triggers (3.02 sec)
  clax.dev (custom domain)
  *.clax.run/* (zone name: clax.run)
Current Version ID: 3f1c9a2e-7b4d-4e8f-9a01-5c6d7e8f9a0b
`;

test("the version ID is the one wrangler deploy names as current", () => {
  assert.equal(versionIdOf(DEPLOYED), "3f1c9a2e-7b4d-4e8f-9a01-5c6d7e8f9a0b");
  assert.equal(versionIdOf(DEPLOYED.replace("Current Version ID: ", "Current Version ID:   ")), "3f1c9a2e-7b4d-4e8f-9a01-5c6d7e8f9a0b");
  // A deploy that printed none (an older wrangler, or a dry run) has none.
  assert.equal(versionIdOf(PARTIAL), null);
  assert.equal(versionIdOf("Current Version ID: not-a-uuid"), null);
  assert.equal(versionIdOf(""), null);
  assert.equal(versionIdOf(undefined), null);
});

test("--no-build deploys only a Worker built from the checked-out commit", () => {
  const head = "0a2f4805a1b2c3d4e5f60718293a4b5c6d7e8f90";
  const wasm = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
  const record = (commit, bytes = wasm) => JSON.stringify({ commit, wasm_sha256: createHash("sha256").update(bytes).digest("hex") });
  assert.equal(builtFromRefusal(wasm, record(head), head), null);
  const other = "ffffffffffffffffffffffffffffffffffffffff";
  assert.match(builtFromRefusal(wasm, record(other), head), /not built from HEAD 0a2f4805a1b2/);
  // Built with no commit given: build.sh leaves no record.
  assert.match(builtFromRefusal(wasm, null, head), /not built from HEAD/);
  assert.match(builtFromRefusal(wasm, "not JSON", head), /not built from HEAD/);
  // Rebuilt after the record was written, by other means than build.sh.
  assert.match(builtFromRefusal(wasm, record(head, Buffer.from("older")), head), /changed after it was built from HEAD 0a2f4805a1b2/);
  // Nothing built at all.
  assert.match(builtFromRefusal(null, record(head), head), /no index_bg\.wasm/);
  // No commit to compare (not a git checkout): nothing to refuse on.
  assert.equal(builtFromRefusal(wasm, null, ""), null);
});

test("--no-build deploys a Worker built from another commit with the checked-out commit's tree", () => {
  // The release candidate is built from the release branch's head; Deploy
  // prod checks out the merge commit on prod, whose tree is the head's.
  const merge = "1111111111111111111111111111111111111111";
  const head = "2222222222222222222222222222222222222222";
  const other = "3333333333333333333333333333333333333333";
  const wasm = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
  const record = (commit) => JSON.stringify({ commit, wasm_sha256: createHash("sha256").update(wasm).digest("hex") });
  assert.equal(builtCommitOf(record(head)), head);
  assert.equal(builtCommitOf("not JSON"), null);
  assert.equal(builtCommitOf(null), null);
  // Only a commit ID: the deploy passes it to git.
  assert.equal(builtCommitOf(JSON.stringify({ commit: "--output=x" })), null);
  const trees = { [merge]: "aaaa", [head]: "aaaa", [other]: "bbbb" };
  assert.equal(builtFromRefusal(wasm, record(head), merge, trees), null);
  assert.match(builtFromRefusal(wasm, record(other), merge, trees), /not built from HEAD 111111111111 or a commit with its tree/);
  // A tree that could not be read is no match.
  assert.match(builtFromRefusal(wasm, record(head), merge, { [merge]: "aaaa" }), /not built from HEAD 111111111111/);
  assert.match(builtFromRefusal(wasm, record(head), merge, {}), /not built from HEAD 111111111111/);
});

test("the reel's addresses become the Worker's REEL_URL and REEL_POSTER_URL, https:// alone", () => {
  assert.deepEqual(reelVars({}), {});
  const video = "https://customer-x.cloudflarestream.com/u/downloads/default.mp4";
  const poster = "https://customer-x.cloudflarestream.com/u/thumbnails/thumbnail.jpg";
  assert.deepEqual(reelVars({ "reel-url": video }), { REEL_URL: video });
  assert.deepEqual(reelVars({ "reel-url": video, "reel-poster-url": poster }), { REEL_URL: video, REEL_POSTER_URL: poster });
  assert.throws(() => reelVars({ "reel-poster-url": poster }), /--reel-poster-url needs --reel-url/);
  assert.throws(() => reelVars({ "reel-url": "http://videos.example/r.mp4" }), /--reel-url takes an https:\/\/ URL/);
  assert.throws(() => reelVars({ "reel-url": video, "reel-poster-url": "nope" }), /--reel-poster-url takes an https:\/\/ URL/);
});

test("CLAX_PREVIEW_SEED is a pr-<N> preview's var alone: never prod, dev, a named env, staging or production", () => {
  const seeded = { CLAX_PREVIEW_SEED: "1" };
  assert.deepEqual(previewVars({ res: envOf("pr-255") }), seeded);
  assert.deepEqual(previewVars({ res: envOf("pr-1") }), seeded);
  for (const name of ["prod", "dev", "pr-0", "pr-12x", "preview", "staging-pr-12"]) {
    assert.deepEqual(previewVars({ res: envOf(name) }), {}, name);
  }
  assert.deepEqual(previewVars({ res: envOf("pr-255"), staging: true }), {});
  assert.deepEqual(previewVars({ res: envOf("pr-255"), production: true }), {});
  assert.deepEqual(previewVars({}), {});
});

// What `wrangler r2 bucket create` printed on an account without R2: the
// reason is on the line after wrangler's own.
const NO_R2 = `
 ⛅️ wrangler 4.149.0 (update available 4.156.2)
───────────────────────────────────────────────
Creating bucket 'clax-assets-preview'...

\x1b[31m✘ \x1b[41;31m[\x1b[41;97mERROR\x1b[41;31m]\x1b[0m \x1b[1mA request to the Cloudflare API (/accounts/c0be/r2/buckets) failed.\x1b[0m

  Please enable R2 through the Cloudflare Dashboard. [code: 10042]
  
  If you think this is a bug, please open an issue at: \x1b[4mhttps://github.com/cloudflare/workers-sdk/issues/new/choose\x1b[0m

🪵  Logs were written to "/home/runner/.config/.wrangler/logs/wrangler.log"
`;

test("a wrangler error keeps Cloudflare's reason, without colour", () => {
  assert.equal(
    wranglerError({ code: 1, out: "", err: NO_R2 }),
    "A request to the Cloudflare API (/accounts/c0be/r2/buckets) failed. Please enable R2 through the Cloudflare Dashboard. [code: 10042]",
  );
  // A one-line error, and no output at all.
  assert.equal(wranglerError({ code: 1, out: "", err: "✘ [ERROR] Missing entry-point\n" }), "Missing entry-point");
  assert.equal(wranglerError({ code: 1, out: "Uploading…\nsomething broke", err: "" }), "something broke");
  assert.equal(wranglerError({ code: 3, out: "", err: "" }), "exit 3");
});

// What `wrangler tail --format json` printed for a request, a queue batch
// and a quiet request: pretty-printed objects one after another, after
// wrangler's own banner.
const TAIL = `Successfully created tail, expires at 2026-11-08T03:00:00Z
Connected to clax-pr-73, waiting for logs...
${JSON.stringify({
  outcome: "ok",
  scriptName: "clax-pr-73",
  exceptions: [],
  logs: [
    { message: ['fork a-jd2eeq9f8zdm: repo_unavailable: {"code": 1}'], level: "error", timestamp: 1 },
    { message: ["an info line"], level: "log", timestamp: 2 },
  ],
  eventTimestamp: Date.UTC(2026, 10, 7, 19, 53, 31),
  event: {
    request: { url: "https://pr-73.clax-staging.dev/mcp?secret=s3cr3t", method: "POST", headers: { authorization: "Bearer clax_x" } },
    response: { status: 200 },
  },
}, null, 2)}
${JSON.stringify({
  outcome: "exception",
  scriptName: "clax-pr-73",
  exceptions: [{ name: "Error", message: "token art_v1_abcDEF123?expires=1762560000 refused" }],
  logs: [{ message: ["recording the pushes to jd2eeq9f8zdm answered 500"], level: "error", timestamp: 3 }],
  eventTimestamp: Date.UTC(2026, 10, 7, 19, 53, 40),
  event: { queue: "clax-artifacts-events-pr-73", batchSize: 1 },
})}
${JSON.stringify({ outcome: "ok", scriptName: "clax-pr-73", exceptions: [], logs: [{ message: ["fine"], level: "log" }], eventTimestamp: 0, event: { request: { url: "https://x/health", method: "GET" } } })}
`;

test("the Worker's errors from wrangler tail: what served each, its errors, credentials masked", () => {
  assert.deepEqual(tailErrors(TAIL), [
    '2026-11-07T19:53:31.000Z clax-pr-73 POST /mcp → 200: error fork a-jd2eeq9f8zdm: repo_unavailable: {"code": 1}',
    "2026-11-07T19:53:40.000Z clax-pr-73 queue clax-artifacts-events-pr-73 (1 message(s)): outcome exception",
    "2026-11-07T19:53:40.000Z clax-pr-73 queue clax-artifacts-events-pr-73 (1 message(s)): exception Error: token art_v1_<masked> refused",
    "2026-11-07T19:53:40.000Z clax-pr-73 queue clax-artifacts-events-pr-73 (1 message(s)): error recording the pushes to jd2eeq9f8zdm answered 500",
    "3 invocation(s) in the log: 2 request, 1 queue",
  ]);
  // The request's query and headers never appear.
  assert.ok(!tailErrors(TAIL).join("\n").includes("s3cr3t"));
  assert.deepEqual(tailErrors("no JSON here\n{not json}\n"), []);
  // A log of requests alone says that no queue batch came.
  const quiet = JSON.stringify({ outcome: "ok", scriptName: "w", logs: [], event: { request: { url: "https://x/health", method: "GET" } } });
  assert.deepEqual(tailErrors(quiet), ["1 invocation(s) in the log: 1 request (no queue batch)"]);
});

test("credentials are masked in what the tail prints", () => {
  assert.equal(maskTokens("Bearer abc.def and bearer x"), "Bearer <masked> and bearer <masked>");
  assert.equal(maskTokens("a secret 0123456789abcdef0123456789abcdef01 here"), "a secret <masked> here");
  assert.equal(maskTokens("/api/artifacts/jd2eeq9f8zdm/fork stays"), "/api/artifacts/jd2eeq9f8zdm/fork stays");
});
