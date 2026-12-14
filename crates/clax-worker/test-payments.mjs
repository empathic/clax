// Buys ClaxBot's credits on the Worker under `wrangler dev --local`
// (src/payments.rs, clax_server::routes::bot), against a stand-in for
// Stripe's API on 127.0.0.1 (fake-stripe.mjs). No request leaves the
// machine. In order:
//
// 1. with nothing configured: the person's view offers no purchase, the
//    purchase routes and the webhook are 503 payments_not_configured; with
//    a live-mode key, or no key, the same;
// 2. configured, on the same state: a purchase makes a checkout at the
//    stand-in with the key and the pack configured, coming back to Settings,
//    Your ClaxBot; unpaid it is 402 not_paid; paid, the confirmation
//    records it once;
// 3. the webhook: unsigned, wrongly signed and stale events are 400
//    bad_signature and grant nothing; a signed checkout.session.completed
//    records its purchase once, delivered again changes nothing, and nor
//    does one for the checkout the browser already confirmed;
// 4. paid on the stand-in's page, whose signed webhook records it, once
//    however often and late it is delivered; and what the stand-in fails,
//    drops or answers in live mode is 502 and grants nothing, its Request-Id
//    in the Worker's log and the key not; one whose answer was lost is the
//    same checkout asked for again;
// 5. after a restart the balance is what it was.
//
// Prints one line per check and a JSON summary; exits non-zero on the first
// failure. `node test-payments.mjs --no-build` skips the build.

import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fakeStripe, signature } from "./fake-stripe.mjs";
import { HERE, STATE, build, pruneRuns, start, writeConfig } from "./harness.mjs";

const ROOT = join(STATE, "payments-test");
const TOKEN = "payments-test-token-0123456789abcdef0123456789abcdef";
// Built here: no real key or secret has these values.
const KEY = ["rk", "test", "workertest"].join("_");
const LIVE = ["sk", "live", "workertest"].join("_");
const WHSEC = ["whsec", "worker", "test"].join("_");
const SESSION = JSON.parse(readFileSync(join(HERE, "../clax-http/src/payments/checkout.session.json"), "utf8"));
const PACK = { pack_credits: 250, amount_minor: 300, currency: "usd", label: "250 test credits" };

const summary = { ok: true, checks: 0 };
function check(cond, what, detail) {
  summary.checks++;
  if (!cond) {
    summary.ok = false;
    throw new Error(`FAIL ${what}${detail === undefined ? "" : `: ${JSON.stringify(detail).slice(0, 1500)}`}`);
  }
  console.log(`ok   ${what}`);
}

async function call(base, method, path, body) {
  const headers = { authorization: `Bearer ${TOKEN}` };
  if (body !== undefined) headers["content-type"] = "application/json";
  const res = await fetch(`${base}${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  const text = await res.text();
  let json;
  try {
    json = JSON.parse(text);
  } catch {
    json = { text };
  }
  return { status: res.status, json };
}

const event = (session) => JSON.stringify({ id: `evt_${session.id}`, object: "event", type: "checkout.session.completed", data: { object: session } });
const now = () => Math.floor(Date.now() / 1000);
const sign = (body, t, secret = WHSEC) => signature(secret, body, t);

async function hook(base, body, signature) {
  const headers = { "content-type": "application/json" };
  if (signature) headers["stripe-signature"] = signature;
  const res = await fetch(`${base}/_clax/stripe/webhook`, { method: "POST", headers, body });
  return { status: res.status, json: await res.json() };
}

const bought = async (base) => (await call(base, "GET", "/api/me/bot")).json.week?.purchased_milli;
const code = (r) => r.json?.error?.code;

async function main() {
  await build();
  pruneRuns(ROOT, 3);
  const dir = join(ROOT, `run-${Date.now()}-${process.pid}`);
  mkdirSync(dir, { recursive: true });
  const stripe = await fakeStripe({ key: KEY, webhookSecret: WHSEC });
  let w;
  const stop = () => (w ? w.stop() : Promise.resolve());
  for (const sig of ["SIGINT", "SIGTERM"]) process.once(sig, () => void stop().then(() => process.exit(130)));
  const vars = { CLAX_TOKEN: TOKEN, CLAX_TEST_ROUTES: "1", CLAX_TEST_STRIPE_BASE: stripe.base };
  const sells = { ...vars, CLAX_BOT_PAYMENTS: JSON.stringify({ provider: "stripe_test", ...PACK }) };
  try {
    // 1. Off unless configured, with a test-mode key.
    let n = 0;
    for (const [what, v] of [["nothing configured", vars], ["no key", sells], ["a live-mode key", { ...sells, STRIPE_TEST_KEY: LIVE }]]) {
      w = await start(dir, writeConfig(dir, v), ++n);
      const me = await call(w.base, "GET", "/api/me/bot");
      check(me.json.purchase?.available === false, `with ${what} no purchase is offered`, me);
      for (const [path, body] of [["/api/me/bot/purchase", {}], ["/api/me/bot/purchase/confirm", { id: "x" }]]) {
        const r = await call(w.base, "POST", path, body);
        check(r.status === 503 && code(r) === "payments_not_configured", `with ${what} ${path} is 503 payments_not_configured`, r);
      }
      const h = await hook(w.base, event(SESSION), sign(event(SESSION), now()));
      check(h.status === 503 && code(h) === "payments_not_configured", `with ${what} and no webhook secret the webhook is 503`, h);
      await w.stop();
    }
    check(stripe.asked.length === 0, "and the provider was asked nothing");

    // 2. A purchase, confirmed on return.
    const config = writeConfig(dir, { ...sells, STRIPE_TEST_KEY: KEY, STRIPE_WEBHOOK_SECRET: WHSEC });
    w = await start(dir, config, ++n);
    let base = w.base;
    const me = await call(base, "GET", "/api/me/bot");
    check(me.json.purchase?.available === true, "configured, the person's view offers a purchase", me);
    let r = await call(base, "POST", "/api/me/bot/purchase", {});
    check(r.status === 200 && r.json.id === "cs_test_w1" && r.json.url === `${stripe.base}/pay/cs_test_w1`, "a purchase answers the checkout's page", r);
    const made = stripe.asked[0];
    check(made.method === "POST" && JSON.stringify(made.auth ?? "").includes(KEY) && made.type.startsWith("application/x-www-form-urlencoded"), "it was made with the key, as a form");
    check(made.form.get("line_items[0][price_data][unit_amount]") === "300" && made.form.get("metadata[credits_milli]") === "250000" && made.form.get("metadata[order]")?.startsWith("ord_"), "for the pack and price configured", [...made.form]);
    check(made.form.get("success_url")?.endsWith("/_clax/buy/return?purchase={CHECKOUT_SESSION_ID}"), "coming back by way of the return page, on to Settings, Buy ClaxBot credits", made.form.get("success_url"));
    r = await call(base, "POST", "/api/me/bot/purchase/confirm", { id: "cs_test_w1" });
    check(r.status === 402 && code(r) === "not_paid" && (await bought(base)) === 0, "unpaid, it is 402 not_paid and grants nothing", r);
    r = await call(base, "POST", "/api/me/bot/purchase/confirm", { id: "cs_test_missing" });
    check(r.status === 502 && code(r) === "payment_provider_error", "an unknown checkout is 502 payment_provider_error", r);
    const first = stripe.made.get("cs_test_w1");
    Object.assign(first, { payment_status: "paid", status: "complete", url: null });
    r = await call(base, "POST", "/api/me/bot/purchase/confirm", { id: "cs_test_w1" });
    check(r.status === 200 && r.json.recorded === true && r.json.week.purchased_milli === 250_000, "paid, the confirmation records it", r);
    r = await call(base, "POST", "/api/me/bot/purchase/confirm", { id: "cs_test_w1" });
    check(r.status === 200 && r.json.recorded === false && r.json.week.purchased_milli === 250_000, "confirmed again it is recorded once", r);

    const versions = new Set(stripe.asked.map((a) => `${a.method} ${a.version}`));
    check(versions.size === 2 && versions.has("POST 2026-09-30.endive") && versions.has("GET 2026-09-30.endive"), "every request names the pinned API version", [...versions]);

    // 3. The webhook, for a second checkout whose browser never returned.
    r = await call(base, "POST", "/api/me/bot/purchase", {});
    check(r.status === 200 && r.json.id === "cs_test_w2", "a second purchase is another checkout", r);
    const second = event({ ...stripe.made.get("cs_test_w2"), payment_status: "paid", status: "complete", url: null });
    const asked = stripe.asked.length;
    for (const [what, sig] of [
      ["an unsigned", undefined],
      ["a malformed", "t=1,v1=00"],
      ["another secret's", sign(second, now(), "other")],
      ["another body's", sign(event(first), now())],
      ["a stale", sign(second, now() - 600)],
    ]) {
      const h = await hook(base, second, sig);
      check(h.status === 400 && code(h) === "bad_signature" && (await bought(base)) === 250_000, `${what} signature is 400 bad_signature and grants nothing`, h);
    }
    let h = await hook(base, second, sign(second, now()));
    check(h.status === 200 && h.json.recorded === true && (await bought(base)) === 500_000, "a signed checkout.session.completed records its purchase", h);
    h = await hook(base, second, sign(second, now()));
    check(h.status === 200 && h.json.recorded === false && (await bought(base)) === 500_000, "delivered again it is recorded once", h);
    h = await hook(base, event(first), sign(event(first), now()));
    check(h.status === 200 && h.json.recorded === false && (await bought(base)) === 500_000, "and the one the browser confirmed is not recorded again", h);
    check(stripe.asked.length === asked, "the webhook asks the provider nothing");

    // 4. Paid on the stand-in's page, and what fails.
    stripe.webhook = `${base}/_clax/stripe/webhook`;
    r = await call(base, "POST", "/api/me/bot/purchase", {});
    let paid = await fetch(r.json.url, { method: "POST", redirect: "manual" });
    check(paid.status === 303 && paid.headers.get("location")?.endsWith(`/_clax/buy/return?purchase=${r.json.id}`) && (await bought(base)) === 750_000, "paid on the page, the webhook records it and the browser comes back", paid.headers.get("location"));
    h = await stripe.deliver(r.json.id);
    check(h.status === 200 && h.json.recorded === false && (await bought(base)) === 750_000, "the same event again is recorded once", h);
    r = await call(base, "POST", "/api/me/bot/purchase", {});
    stripe.hold = true;
    paid = await fetch(r.json.url, { method: "POST", redirect: "manual" });
    check(paid.status === 303 && (await bought(base)) === 750_000, "a webhook held back grants nothing yet");
    h = await stripe.deliver(r.json.id, { madeSecondsAgo: 7200 });
    check(h.status === 200 && h.json.recorded === true && (await bought(base)) === 1_000_000, "delivered two hours late it records its purchase", h);
    const failed = [];
    for (const fault of ["decline", "rate_limit", "api_error", "livemode", "drop"]) {
      stripe.next(fault);
      r = await call(base, "POST", "/api/me/bot/purchase", {});
      check(r.status === 502 && code(r) === "payment_provider_error" && (await bought(base)) === 1_000_000, `${fault} at the provider is 502 payment_provider_error and grants nothing`, r);
      if (["decline", "rate_limit", "api_error"].includes(fault)) failed.push(stripe.asked.at(-1).id);
    }
    const checkouts = stripe.made.size;
    r = await call(base, "POST", "/api/me/bot/purchase", {});
    check(r.status === 200 && stripe.made.size === checkouts && stripe.made.has(r.json.id), "asked again after a lost answer, it is the same checkout", r);
    await w.stop();
    const log = readFileSync(w.log, "utf8");
    check(failed.length === 3 && failed.every((id) => log.includes(id)), "each refusal's Request-Id is in the Worker's log", { failed, log: log.slice(-1200) });
    check(!log.includes(KEY) && !log.includes(WHSEC), "and neither the key nor the webhook secret is");

    // 5. Kept across a restart.
    w = await start(dir, config, ++n);
    base = w.base;
    check((await bought(base)) === 1_000_000, "after a restart the balance is what it was");
  } finally {
    await stop();
    await stripe.close();
  }
  console.log(JSON.stringify({ ...summary, dir }));
}

main().catch((e) => {
  console.error(e instanceof Error ? e.message : e);
  console.log(JSON.stringify({ ...summary, ok: false }));
  process.exit(1);
});
