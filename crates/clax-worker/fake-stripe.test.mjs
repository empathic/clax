// Tests of the stand-in for Stripe (fake-stripe.mjs): what it refuses, what
// it replays, the failures it gives on request and the webhooks it sends.
//
//   node --test crates/clax-worker/fake-stripe.test.mjs
import assert from "node:assert/strict";
import { createHash, createHmac } from "node:crypto";
import { createServer } from "node:http";
import { test } from "node:test";
import { SPEC, fakeStripe } from "./fake-stripe.mjs";

// Built here: no real key or secret has these values.
const KEY = ["rk", "test", "standin"].join("_");
const WHSEC = ["whsec", "standin"].join("_");
const VERSION = "2026-09-30.endive";

// What crates/clax-http/src/payments.rs sends.
const FORM = {
  mode: "payment",
  success_url: "https://clax.example/settings/claxbot?purchase={CHECKOUT_SESSION_ID}",
  cancel_url: "https://clax.example/settings/claxbot",
  client_reference_id: "u_1",
  "line_items[0][quantity]": "1",
  "line_items[0][price_data][currency]": "usd",
  "line_items[0][price_data][unit_amount]": "1000",
  "line_items[0][price_data][product_data][name]": "1,000 ClaxBot tokens",
  "metadata[person]": "u_1",
  "metadata[credits_milli]": "1000000",
};

async function up(t) {
  const s = await fakeStripe({ key: KEY, webhookSecret: WHSEC });
  t.after(() => s.close());
  const ask = async (method, path, { form, headers = {}, idem } = {}) => {
    const h = { authorization: `Bearer ${KEY}`, "stripe-version": VERSION, ...headers };
    if (idem) h["idempotency-key"] = idem;
    for (const k of Object.keys(h)) if (h[k] === undefined) delete h[k];
    const r = await fetch(`${s.base}${path}`, { method, headers: h, body: form && new URLSearchParams(form) });
    return { status: r.status, id: r.headers.get("request-id"), replayed: r.headers.get("idempotent-replayed"), json: await r.json() };
  };
  const make = (over = {}, opts = {}) => ask("POST", "/v1/checkout/sessions", { form: { ...FORM, ...over }, ...opts });
  return { s, ask, make };
}

test("what Clax sends makes an open, unpaid test-mode session, which reads back", async (t) => {
  const { ask, make } = await up(t);
  const r = await make();
  assert.equal(r.status, 200);
  assert.deepEqual(
    [r.json.object, r.json.livemode, r.json.payment_status, r.json.client_reference_id, r.json.amount_total, r.json.currency, r.json.metadata],
    ["checkout.session", false, "unpaid", "u_1", 1000, "usd", { person: "u_1", credits_milli: "1000000" }],
  );
  const back = await ask("GET", `/v1/checkout/sessions/${r.json.id}`);
  assert.deepEqual([back.status, back.json.id], [200, r.json.id]);
  assert.equal((await ask("GET", "/v1/checkout/sessions/cs_test_gone")).json.error.code, "resource_missing");
});

test("the spec excerpt is the one its hash names", () => {
  assert.equal(SPEC.version, VERSION);
  assert.equal(createHash("sha256").update(JSON.stringify(SPEC.schemas)).digest("hex"), SPEC.schemas_sha256);
});

test("a missing or wrong key is refused", async (t) => {
  const { make } = await up(t);
  for (const authorization of [undefined, "Bearer nope", `Basic ${KEY}`]) {
    assert.equal((await make({}, { headers: { authorization } })).status, 401, String(authorization));
  }
});

test("a missing or another API version is refused", async (t) => {
  const { make, ask } = await up(t);
  for (const v of [undefined, "2020-08-27"]) {
    assert.equal((await make({}, { headers: { "stripe-version": v } })).status, 400, String(v));
    assert.equal((await ask("GET", "/v1/checkout/sessions/cs_test_w1", { headers: { "stripe-version": v } })).status, 400, String(v));
  }
});

test("a field Stripe's spec lacks, or of another type, is refused and named", async (t) => {
  const { make, ask } = await up(t);
  for (const [field, value, param] of [
    ["colour", "red", "colour"],
    ["line_items[0][price_data][amount]", "1", "line_items[0][price_data][amount]"],
    ["line_items[0][price_data][unit_amount]", "ten", "line_items[0][price_data][unit_amount]"],
    ["line_items[0][quantity]", "1.5", "line_items[0][quantity]"],
    ["mode", "gift", "mode"],
    ["client_reference_id", "x".repeat(201), "client_reference_id"],
    ["success_url[0]", "x", "success_url[0]"],
    ["metadata[a][b]", "x", "metadata[a]"],
    ["automatic_tax[liability][account]", "acct", "automatic_tax[enabled]"],
  ]) {
    const r = await make({ [field]: value });
    assert.deepEqual([r.status, r.json.error?.type, r.json.error?.param], [400, "invalid_request_error", param], field);
  }
  assert.equal((await make({ colour: "red" })).json.error.code, "parameter_unknown");
  assert.equal((await ask("GET", "/v1/checkout/sessions/cs_test_w1?colour=red")).json.error.code, "parameter_unknown");
});

test("a repeated idempotency key replays the answer, and refuses another form", async (t) => {
  const { s, make } = await up(t);
  const first = await make({}, { idem: "k1" });
  const again = await make({}, { idem: "k1" });
  assert.deepEqual([again.status, again.json.id, again.replayed], [200, first.json.id, "true"]);
  assert.equal(s.made.size, 1);
  const other = await make({ client_reference_id: "u_2" }, { idem: "k1" });
  assert.deepEqual([other.status, other.json.error?.type], [400, "idempotency_error"]);
  assert.notEqual((await make({}, { idem: "k2" })).json.id, first.json.id);
  // What fails validation is not kept.
  assert.equal((await make({ colour: "red" }, { idem: "k3" })).status, 400);
  assert.equal((await make({}, { idem: "k3" })).status, 200);
  assert.equal((await make({}, { idem: "k".repeat(256) })).status, 400);
});

test("it fails as asked, once each", async (t) => {
  const { s, make } = await up(t);
  for (const [fault, status, type] of [
    ["decline", 402, "card_error"],
    ["rate_limit", 429, "invalid_request_error"],
    ["api_error", 500, "api_error"],
  ]) {
    s.next(fault);
    const r = await make();
    assert.deepEqual([r.status, r.json.error.type], [status, type]);
    assert.equal((await make()).status, 200);
  }
  s.next("livemode");
  assert.equal((await make()).json.livemode, true);
  assert.equal((await make()).json.livemode, false);
  assert.throws(() => s.next("typo"));
  // A 500 is kept under its key; a 429 is not.
  s.next("api_error");
  assert.equal((await make({}, { idem: "e1" })).status, 500);
  assert.equal((await make({}, { idem: "e1" })).status, 500);
  s.next("rate_limit");
  assert.equal((await make({}, { idem: "e2" })).status, 429);
  assert.equal((await make({}, { idem: "e2" })).status, 200);
});

test("a dropped connection loses the answer, not the session", async (t) => {
  const { s, make } = await up(t);
  s.next("drop");
  await assert.rejects(make({}, { idem: "d1" }));
  assert.equal(s.made.size, 1);
  const again = await make({}, { idem: "d1" });
  assert.deepEqual([again.status, s.made.size], [200, 1]);
});

test("every answer carries a Request-Id of its own", async (t) => {
  const { s, make, ask } = await up(t);
  s.next("api_error");
  const ids = [await make(), await make(), await make({ colour: "red" }), await make({}, { headers: { authorization: undefined } }), await ask("GET", "/v1/checkout/sessions/cs_test_gone")].map((r) => r.id);
  for (const id of ids) assert.match(id ?? "", /^req_\w+$/);
  assert.equal(new Set(ids).size, ids.length);
});

test("paying on its page pays, returns and sends a signed webhook, again and late on request", async (t) => {
  const { s, make } = await up(t);
  const got = [];
  const hook = createServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      got.push({ raw, sig: req.headers["stripe-signature"] });
      res.writeHead(200).end("{}");
    });
  });
  await new Promise((r) => hook.listen(0, "127.0.0.1", r));
  t.after(() => new Promise((r) => hook.close(r)));
  s.webhook = `http://127.0.0.1:${hook.address().port}/hook`;

  const { json } = await make();
  assert.ok(json.url.startsWith(`${s.base}/pay/`));
  assert.match(await (await fetch(json.url)).text(), /1,000 ClaxBot tokens/);
  const declined = await fetch(json.url, { method: "POST", body: new URLSearchParams({ outcome: "decline" }), redirect: "manual" });
  assert.deepEqual([declined.status, s.made.get(json.id).payment_status, got.length], [402, "unpaid", 0]);
  const paid = await fetch(json.url, { method: "POST", redirect: "manual" });
  assert.deepEqual([paid.status, paid.headers.get("location")], [303, FORM.success_url.replace("{CHECKOUT_SESSION_ID}", json.id)]);
  assert.equal(s.made.get(json.id).payment_status, "paid");
  assert.equal(got.length, 1);
  const { t: at, v1 } = Object.fromEntries(got[0].sig.split(",").map((p) => p.split("=")));
  assert.equal(v1, createHmac("sha256", WHSEC).update(`${at}.${got[0].raw}`).digest("hex"));
  const ev = JSON.parse(got[0].raw);
  assert.deepEqual([ev.object, ev.type, ev.api_version, ev.livemode, ev.data.object.id, ev.data.object.payment_status], ["event", "checkout.session.completed", VERSION, false, json.id, "paid"]);
  // The same event again.
  await s.deliver(json.id);
  assert.equal(JSON.parse(got[1].raw).id, ev.id);
  // Held at payment, then delivered as a late retry: its own signature now.
  const held = (await make()).json;
  s.hold = true;
  await fetch(held.url, { method: "POST", redirect: "manual" });
  assert.equal(got.length, 2);
  await s.deliver(held.id, { madeSecondsAgo: 7200 });
  const late = JSON.parse(got[2].raw);
  const lateAt = Number(/^t=(\d+)/.exec(got[2].sig)[1]);
  assert.equal(late.data.object.id, held.id);
  assert.equal(lateAt - late.created, 7200);
});
