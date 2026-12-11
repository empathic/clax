// A stand-in for Stripe's Checkout Sessions, for tests: an http server on
// 127.0.0.1 that keeps what it makes, and no request leaves the machine. It
// holds no real key. What it asks of a request is the pinned excerpt of
// Stripe's published OpenAPI spec in stripe-checkout-sessions.json (which
// names its source and hash); its sessions start from Stripe's own example
// (crates/clax-http/src/payments/checkout.session.json).
//
// It stands for Stripe's documented behaviour, and cannot show that Stripe
// behaves so. Not documented, and chosen here: the 400 of an
// `idempotency_error` and of a request without the pinned version (Stripe
// falls back to the account's own), the 404 of `resource_missing`, and the
// `type` of the 429. Only a bearer key is taken, though Stripe also takes
// Basic.
import { createHash, createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), "utf8"));
const SESSION = read("../clax-http/src/payments/checkout.session.json");
export const SPEC = read("stripe-checkout-sessions.json");

const FAULTS = ["decline", "rate_limit", "api_error", "drop", "livemode"];

class Refusal extends Error {
  constructor(status, error) {
    super(error.message);
    this.status = status;
    this.error = { type: "invalid_request_error", ...error };
  }
}
const bad = (param, message, code) => new Refusal(400, { message, param, ...(code && { code }) });

/** `a[b][0]=v` pairs as nested Maps, a repeated or malformed name refused. */
function decode(text) {
  const root = new Map();
  for (const [name, value] of new URLSearchParams(text)) {
    const m = /^([^[\]]+)((?:\[[^[\]]+\])*)$/.exec(name);
    if (!m) throw bad(name, `Invalid parameter name: ${name}`);
    const path = [m[1], ...[...m[2].matchAll(/\[([^[\]]+)\]/g)].map((x) => x[1])];
    const last = path.pop();
    let at = root;
    for (const p of path) {
      if (!at.has(p)) at.set(p, new Map());
      at = at.get(p);
      if (!(at instanceof Map)) throw bad(name, `Invalid parameter: ${name}`);
    }
    if (at.has(last)) throw bad(name, `Repeated parameter: ${name}`);
    at.set(last, value);
  }
  return root;
}

const under = (param, key) => (param ? `${param}[${key}]` : key);

/** Refuses `node` at `param` where `schema` does not have it. */
function validate(schema, node, param) {
  if (schema.anyOf) {
    let first;
    for (const s of schema.anyOf) {
      try {
        return validate(s, node, param);
      } catch (e) {
        first ??= e;
      }
    }
    throw first;
  }
  if (schema.type === "object" || schema.type === "array") {
    if (!(node instanceof Map)) throw bad(param, `Invalid ${schema.type}`);
    for (const r of schema.required ?? []) {
      if (!node.has(r)) throw bad(under(param, r), `Missing required param: ${under(param, r)}.`, "parameter_missing");
    }
    for (const [k, v] of node) {
      const at = under(param, k);
      const known = schema.properties && Object.hasOwn(schema.properties, k) ? schema.properties[k] : undefined;
      const more = typeof schema.additionalProperties === "object" ? schema.additionalProperties : undefined;
      const inner = schema.type === "array" ? (/^\d+$/.test(k) ? schema.items : undefined) : (known ?? more);
      if (!inner) throw bad(at, `Received unknown parameter: ${at}`, "parameter_unknown");
      validate(inner, v, at);
    }
    return;
  }
  const fits = typeof node === "string" && {
    string: () => (schema.maxLength === undefined || node.length <= schema.maxLength)
      && (!schema.enum || schema.enum.includes(node))
      && (schema.format !== "currency" || /^[a-z]{3}$/i.test(node)),
    integer: () => /^-?\d+$/.test(node),
    number: () => node !== "" && Number.isFinite(Number(node)),
    boolean: () => node === "true" || node === "false",
  }[schema.type]?.();
  if (!fits) throw bad(param, `Invalid ${schema.enum ? `one of ${schema.enum.join(", ")}` : schema.type}: ${param}`);
}

const escape = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const seconds = () => Math.floor(Date.now() / 1000);

/** The `Stripe-Signature` of `body` at `t`, by docs.stripe.com/webhooks. */
export const signature = (secret, body, t) => `t=${t},v1=${createHmac("sha256", secret).update(`${t}.${body}`).digest("hex")}`;

/**
 * Starts it, taking only `key` and the spec's version. What it answers with:
 *
 * - `asked`, the requests it got, and `made`, the sessions by ID;
 * - `next(fault)`: the next request is answered with that failure
 *   ("decline", "rate_limit", "api_error", "drop"), or its session is
 *   "livemode";
 * - `webhook`: where a payment's event goes, signed with `webhookSecret`
 *   (none by default); `hold` keeps it back; `deliver(id)` sends it, or
 *   sends it again, as made `madeSecondsAgo`.
 */
export function fakeStripe({ key, webhookSecret }) {
  const asked = [];
  const made = new Map();
  const names = new Map();
  const kept = new Map();
  const events = new Map();
  let fault;
  let requests = 0;

  const fake = {
    asked, made, webhook: undefined, hold: false,
    next(f) {
      if (!FAULTS.includes(f)) throw new Error(`no such fault: ${f}`);
      fault = f;
    },
    async deliver(id, { madeSecondsAgo } = {}) {
      const e = events.get(id);
      const t = seconds();
      if (madeSecondsAgo !== undefined) e.created = t - madeSecondsAgo;
      const body = JSON.stringify(e);
      const headers = { "content-type": "application/json", "stripe-signature": signature(webhookSecret, body, t) };
      const res = await fetch(fake.webhook, { method: "POST", headers, body });
      return { status: res.status, json: await res.json() };
    },
  };
  const take = (...which) => {
    const f = which.includes(fault) ? fault : undefined;
    if (f) fault = undefined;
    return f;
  };

  function create(form) {
    const line = form.get("line_items").get("0");
    const price = line.get("price_data");
    const id = `cs_test_w${made.size + 1}`;
    const s = {
      ...SESSION, id, livemode: take("livemode") !== undefined,
      payment_status: "unpaid", status: "open", url: `${fake.base}/pay/${id}`,
      success_url: form.get("success_url") ?? null, cancel_url: form.get("cancel_url") ?? null,
      client_reference_id: form.get("client_reference_id") ?? null,
      amount_total: Number(price.get("unit_amount")) * Number(line.get("quantity")),
      currency: price.get("currency").toLowerCase(),
      metadata: Object.fromEntries(form.get("metadata") ?? []),
    };
    made.set(id, s);
    names.set(id, price.get("product_data")?.get("name"));
    return s;
  }

  function answer(req, url, raw) {
    if (req.headers.authorization !== `Bearer ${key}`) throw new Refusal(401, { message: "Invalid API Key provided" });
    if (req.headers["stripe-version"] !== SPEC.version) throw new Refusal(400, { message: `This stand-in takes only Stripe-Version ${SPEC.version}` });
    if (take("rate_limit")) throw new Refusal(429, { code: "rate_limit", message: "Too many requests" });

    const one = /^\/v1\/checkout\/sessions\/([^/]+)$/.exec(url.pathname);
    if (req.method === "GET" && one) {
      const params = SPEC.schemas.get.filter((p) => p.in === "query");
      validate({ type: "object", properties: Object.fromEntries(params.map((p) => [p.name, p.schema])) }, decode(url.search.slice(1)));
      if (take("api_error")) throw new Refusal(500, { type: "api_error", message: "An unknown error occurred" });
      const s = made.get(decodeURIComponent(one[1]));
      if (!s) throw new Refusal(404, { code: "resource_missing", message: "No such checkout.session", param: "session" });
      return { status: 200, body: s, drop: take("drop") };
    }
    if (req.method !== "POST" || url.pathname !== "/v1/checkout/sessions") throw new Refusal(404, { message: "Unrecognized request URL" });
    if (!/^application\/x-www-form-urlencoded\b/.test(req.headers["content-type"] ?? "")) throw new Refusal(400, { message: "The body is not a form" });
    if (url.search) throw bad(url.search, "Parameters go in the form");
    const form = decode(raw);
    validate(SPEC.schemas.post, form);
    // What the spec leaves optional and this stand-in's session needs.
    const line = form.get("line_items")?.get("0");
    for (const p of ["currency", "unit_amount"]) {
      if (!line?.get("price_data")?.get(p)) throw bad(`line_items[0][price_data][${p}]`, "This stand-in needs an inline price");
    }
    if (!line.get("quantity")) throw bad("line_items[0][quantity]", "This stand-in needs a quantity");

    const idem = req.headers["idempotency-key"];
    if (idem !== undefined && idem.length > 255) throw new Refusal(400, { message: "Idempotency keys are 255 characters at most" });
    const sent = createHash("sha256").update(raw).digest("hex");
    const before = idem === undefined ? undefined : kept.get(idem);
    if (before && before.sent !== sent) {
      throw new Refusal(400, { type: "idempotency_error", message: "Keys for idempotent requests can only be used with the same parameters they were first used with" });
    }
    if (before) return { ...before, replayed: true };
    const failed = take("decline", "api_error");
    const out = failed === "decline"
      ? { status: 402, body: { error: { type: "card_error", code: "card_declined", message: "Your card was declined." } } }
      : failed
        ? { status: 500, body: { error: { type: "api_error", message: "An unknown error occurred" } } }
        : { status: 200, body: create(form) };
    // As answered now: paying later does not change what is replayed.
    if (idem !== undefined) kept.set(idem, { ...out, body: structuredClone(out.body), sent });
    return { ...out, drop: take("drop") };
  }

  /** The page a person pays on. */
  async function page(req, res, id, raw) {
    const html = (status, text) => res.writeHead(status, { "content-type": "text/html; charset=utf-8" }).end(`<!doctype html><title>Test payment</title>${text}`);
    const s = made.get(id);
    if (!s) return html(404, "<p>No such checkout.</p>");
    if (s.status !== "open") return html(409, "<p>This checkout is complete.</p>");
    if (req.method !== "POST") {
      return html(200, `<h1>${escape(names.get(id) ?? "")}</h1><p>${s.amount_total} ${escape(s.currency)}, in test mode</p>`
        + `<form method="post"><button name="outcome" value="pay">Pay</button> <button name="outcome" value="decline">Decline</button></form>`);
    }
    if (new URLSearchParams(raw).get("outcome") === "decline") return html(402, "<p>Your card was declined.</p>");
    Object.assign(s, { payment_status: "paid", status: "complete", url: null });
    events.set(id, {
      id: `evt_${events.size + 1}`, object: "event", api_version: SPEC.version, created: seconds(),
      livemode: s.livemode, type: "checkout.session.completed", data: { object: structuredClone(s) },
    });
    if (fake.webhook && !fake.hold) await fake.deliver(id);
    return res.writeHead(303, { location: (s.success_url ?? fake.base).replace("{CHECKOUT_SESSION_ID}", id) }).end();
  }

  const server = createServer((req, res) => {
    let raw = "";
    req.on("data", (c) => (raw += c));
    req.on("end", () => {
      const url = new URL(req.url, "http://x");
      const pay = /^\/pay\/([^/]+)$/.exec(url.pathname);
      if (pay) return void page(req, res, pay[1], raw).catch((e) => res.writeHead(500).end(String(e)));
      const id = `req_standin${++requests}`;
      asked.push({
        method: req.method, url: req.url, auth: req.headers.authorization, version: req.headers["stripe-version"],
        type: req.headers["content-type"], form: new URLSearchParams(raw), id,
      });
      let out;
      try {
        out = answer(req, url, raw);
      } catch (e) {
        if (!(e instanceof Refusal)) throw e;
        out = { status: e.status, body: { error: e.error } };
      }
      if (out.drop) return void req.socket.destroy();
      res.writeHead(out.status, { "content-type": "application/json", "request-id": id, ...(out.replayed && { "idempotent-replayed": "true" }) });
      return void res.end(JSON.stringify(out.body));
    });
  });
  fake.close = () => new Promise((r) => {
    server.close(r);
    server.closeAllConnections();
  });
  return new Promise((done) => server.listen(0, "127.0.0.1", () => {
    fake.base = `http://127.0.0.1:${server.address().port}`;
    done(fake);
  }));
}
