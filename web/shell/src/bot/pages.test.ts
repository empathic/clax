import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../../bridge/test/trusted";
import { settle, stubFetch } from "../people/fixtures";
import { flush, mount } from "../test/svelte";
import AuditPage from "./AuditPage.svelte";
import BuyPage from "./BuyPage.svelte";
import { errorDetail, meBot, settings, week } from "./fixtures";
import { forget } from "./me";
import MePage from "./MePage.svelte";
import SettingsPage from "./SettingsPage.svelte";
import UsageBanner from "./UsageBanner.svelte";

const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const type = (el: HTMLInputElement, text: string) => flush(() => { el.value = text; el.dispatchEvent(new Event("input", { bubbles: true })); });
const choose = (el: HTMLSelectElement, value: string) => flush(() => { el.value = value; el.dispatchEvent(new Event("change", { bubbles: true })); });
const button = (root: Element, text: string | RegExp) => [...root.querySelectorAll("button")].find(b => (typeof text === "string" ? b.textContent?.trim() === text : text.test(b.textContent ?? "")))!;

beforeEach(() => { forget(); });
afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

describe("Settings", () => {
  it("shows every field with its source and pending value, read-only from the environment, and writes what changed to config.toml", async () => {
    const calls = stubFetch({
      "GET /api/settings": settings({ fields: settings().fields.map(f => (f.key === "serve.port" ? { ...f, note: "the daemon listens on 7480, not the configured 7481" } : f)) }),
      "PUT /api/settings": { ...settings(), written: ["bot.api_key_env", "bot.enabled"], restart_required: true },
      "GET /api/admin/provider/models": { models: [{ id: "claude-sonnet-5-5", display_name: "Claude Sonnet 5.5" }, { id: "claude-opus-5-5", display_name: "Claude Opus 5.5" }], fetched_at: "x" },
      "POST /api/admin/provider/test": { ok: false, latency_ms: 0, error: "401 invalid x-api-key" },
    });
    const m = mount(SettingsPage, {});
    await settle();
    expect([...m.root.querySelectorAll(".bcard h3")].map(h => h.textContent)).toEqual(["[serve]", "[bot]"]);
    const port = m.root.querySelector<HTMLInputElement>("#set-serve-port")!;
    expect(port.readOnly).toBe(true);
    const portField = port.closest(".field")!.textContent!;
    expect(portField).toContain("env CLAX_SERVE__PORT");
    expect(portField).toContain("the daemon listens on 7480, not the configured 7481");
    // A value the next start takes is marked.
    const keyEnv = m.root.querySelector<HTMLInputElement>("#set-bot-api-key-env")!;
    expect(keyEnv.closest(".field")!.querySelector(".pend")!.textContent).toBe("after restart: CLAX_KEY");
    expect(keyEnv.closest(".field")!.textContent).toContain("Or set CLAX_BOT__API_KEY_ENV");
    // A model field is the provider's model selector, with Test connection.
    const model = m.root.querySelector<HTMLSelectElement>("select#set-bot-models-default")!;
    expect([...model.options].map(o => o.value)).toContain("claude-opus-5-5");
    click(button(m.root, "Test connection"));
    await settle();
    expect(m.root.querySelector('[role="status"] .err')!.textContent).toBe("The call failed: 401 invalid x-api-key");
    // Nothing changed yet: Save does nothing.
    click(button(m.root, "Save to config.toml"));
    expect(calls.some(c => c.method === "PUT")).toBe(false);
    type(keyEnv, "CLAX_KEY");
    click(m.root.querySelector('[role="switch"][aria-label="bot.enabled"]')!);
    click(button(m.root, "Save to config.toml"));
    await settle();
    expect(calls.find(c => c.method === "PUT")).toEqual({ url: "/api/settings", method: "PUT", body: { set: { "bot.enabled": false, "bot.api_key_env": "CLAX_KEY" } } });
    expect(m.root.querySelector('[role="status"]')!.textContent).toBe("Saved 2 to config.toml. Restart Clax for them to take effect.");
  });

  it("says when Clax started without its config.toml, and which tables do not check", async () => {
    stubFetch({ "GET /api/settings": settings({ started_with_invalid_config: true, start_error: "config.toml line 3: expected a table", problems: [{ table: "sample", message: "max_tokens must be at least 16" }] }) });
    const m = mount(SettingsPage, {});
    await settle();
    const alerts = [...m.root.querySelectorAll('[role="alert"]')].map(a => a.textContent);
    expect(alerts[0]).toContain("Clax started without its config.toml: config.toml line 3: expected a table");
    expect(alerts[1]).toBe("[sample] is not used: max_tokens must be at least 16");
  });

  it("on a daemon without a configuration screen, says where it is configured", async () => {
    stubFetch({});
    const m = mount(SettingsPage, {});
    await settle();
    expect(m.root.textContent).toContain("This Clax has no configuration screen");
  });
});

describe("You", () => {
  const onKey = () => history.replaceState(null, "", "/settings/claxbot?tab=key");
  beforeEach(() => { history.replaceState(null, "", "/settings/claxbot"); });
  afterEach(() => { history.replaceState(null, "", "/"); });

  it("shows the week, sets the person's own key write-only, and turns using it on", async () => {
    let me = meBot();
    const calls = stubFetch({
      "GET /api/me/bot": () => me,
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [{ line: "compute", label: "Script compute", unit: "cpu_gb_s", qty: 412, credits_milli: 310_000 }], runs: [{ id: "r1", artifact_id: "7q3k9mzx2b4t", artifact_title: "Grocery splitter", started_at: "2026-10-21T14:02:00Z", status: "finished", scripts: 3, cpu_gb_s: 8, key_source: "own", credits_milli: 6000, tokens: 38_200, lines: [] }] },
      "PUT /api/me/bot/key": () => { me = meBot({ key: { own: { set: true, last4: "4f2c", set_at: "2026-10-21T14:00:00Z", last_ok_at: null }, use_own: false } }); return me; },
      "PUT /api/me/bot": (b: { use_own: boolean }) => { me = { ...me, key: { ...me.key, use_own: b.use_own } }; return me; },
    });
    let m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    expect(m.root.querySelector(".mew")!.textContent).toContain("310 of 2,000 credits");
    expect(m.root.querySelector(".mew")!.textContent).toContain("Resets Monday, Oct 26");
    expect(m.root.querySelector(".me-lines")!.textContent).toBe("310 creditsScript compute · 412 CPU·MiB·ms");
    const use = () => m.root.querySelector<HTMLElement>('[role="switch"][aria-label="Use my own Anthropic key"]');
    const run = m.root.querySelector<HTMLAnchorElement>(".mer tbody a")!;
    expect(run.textContent).toBe("Grocery splitter");
    expect(run.getAttribute("href")).toBe("/a/7q3k9mzx2b4t#run=r1");
    expect(run.closest("tr")!.textContent).toContain("8 CPU·GB-s");
    // The key is on the other tab.
    expect(use()).toBeNull();
    m.unmount();
    onKey();
    m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    expect(use()!.getAttribute("aria-disabled")).toBe("true");
    click(button(m.root, /^Set/));
    const input = m.root.querySelector<HTMLInputElement>('input[type="password"]')!;
    type(input, "sk-ant-mine-4f2c");
    flush(() => input.form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
    await settle();
    expect(calls.find(c => c.url === "/api/me/bot/key")!.body).toEqual({ key: "sk-ant-mine-4f2c" });
    expect(m.root.querySelector(".bkey-s")!.textContent).toContain("ending 4f2c");
    click(m.root.querySelector('[role="switch"][aria-label="Use my own Anthropic key"]')!);
    await settle();
    expect(calls.find(c => c.url === "/api/me/bot" && c.method === "PUT")!.body).toEqual({ use_own: true });
    expect(m.root.querySelector('[role="switch"][aria-label="Use my own Anthropic key"]')!.getAttribute("aria-checked")).toBe("true");
  });

  it("me_shows_the_web_switch_and_prices", async () => {
    onKey();
    let me = meBot();
    const calls = stubFetch({
      "GET /api/me/bot": () => me,
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
      "PUT /api/me/bot": (b: { web: boolean }) => { me = meBot({ web: { on: b.web, offered: true, operations: { search: true, fetch: true }, why_off: b.web ? null : "person_off", prices: { search_milli: 25, fetch_milli: 50 } } }); return me; },
    });
    const m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    const sw = m.root.querySelector<HTMLElement>('[role="switch"][aria-label="Let ClaxBot search and read the web"]')!;
    expect(sw.getAttribute("aria-checked")).toBe("true");
    expect(sw.getAttribute("aria-disabled")).toBeNull();
    expect(m.root.querySelector(".mew-web")!.textContent).toContain("Searches cost 25 credits and reading a page 50 credits, per thousand requests.");
    click(sw);
    await settle();
    expect(calls.some(c => c.url === "/api/admin/pricing")).toBe(false);
    expect(calls.find(c => c.method === "PUT")!.body).toEqual({ web: false });
    const off = m.root.querySelector<HTMLElement>('[role="switch"][aria-label="Let ClaxBot search and read the web"]')!;
    // Their own choice: off, and still theirs to turn on.
    expect([off.getAttribute("aria-checked"), off.getAttribute("aria-disabled")]).toEqual(["false", null]);
  });

  it("me_offers_only_reading_where_the_instance_cannot_search", async () => {
    onKey();
    stubFetch({
      "GET /api/me/bot": meBot({ web: { on: true, offered: true, operations: { search: false, fetch: true }, why_off: null, prices: { search_milli: 25, fetch_milli: 50 } } }),
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
    });
    const m = mount(MePage, {});
    await settle();
    const sw = m.root.querySelector<HTMLElement>('[role="switch"][aria-label="Let ClaxBot read web pages"]')!;
    expect(sw.getAttribute("aria-checked")).toBe("true");
    const note = m.root.querySelector(".mew-web")!.textContent!;
    expect(note).toContain("ClaxBot may read web pages for you; the pages a run reads can carry data out. Reading a page 50 credits, per thousand requests.");
    expect(note).not.toContain("Searches");
  });

  it("me_disables_the_switch_when_off_on_the_instance", async () => {
    onKey();
    for (const [why, text] of [["admin_off", "Off on this instance"], ["not_configured", "Not configured"]] as const) {
      stubFetch({
        "GET /api/me/bot": meBot({ web: { on: true, offered: false, operations: { search: false, fetch: false }, why_off: why, prices: { search_milli: null, fetch_milli: null } } }),
        "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
      });
      const m = mount(MePage, {});
      await settle();
      const sw = m.root.querySelector<HTMLElement>('[role="switch"][aria-label="Let ClaxBot search and read the web"]')!;
      expect([sw.getAttribute("aria-checked"), sw.getAttribute("aria-disabled")]).toEqual(["false", "true"]);
      expect(m.root.querySelector(".mew-web")!.textContent).toContain(text);
      m.unmount();
    }
  });

  it("shows the person's own key's last failed request, what the provider said, and keeps its problem line", async () => {
    // An address naming one of the tab's headings opens it too.
    history.replaceState(null, "", "/settings/claxbot#me-k");
    const auth = errorDetail({ class: "auth", status: 401, type: "authentication_error", message: "invalid x-api-key", request_id: "req_011Mine" });
    stubFetch({
      "GET /api/me/bot": meBot({ key: { own: { set: true, last4: "4f2c", set_at: "2026-10-21T13:00:00Z", last_ok_at: null, problem: "your key: it was set for https://api.anthropic.com; set it again", last_problem: { ...auth, at: "2026-10-21T13:55:00Z" } }, use_own: true } }),
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
    });
    const m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    const last = m.root.querySelector(".mek-last")!;
    expect(last.querySelector(".merr-lead")!.textContent).toBe("The last request with this key failed 10 min ago: the model provider refused the key.");
    expect(last.querySelector(".merr-said")!.textContent).toBe("The provider said: “invalid x-api-key”");
    expect(last.querySelector(".merr-meta")!.textContent).toBe("HTTP 401 · authentication_error · request req_011Mine");
    expect(last.querySelector(".merr-next")).toBeNull();
    expect(m.root.querySelector(".mek-problem")!.textContent).toBe("your key: it was set for https://api.anthropic.com; set it again");
  });

  it("shows no last failure for a key that has none", async () => {
    onKey();
    stubFetch({
      "GET /api/me/bot": meBot({ key: { own: { set: true, last4: "4f2c", set_at: "2026-10-21T13:00:00Z", last_ok_at: "2026-10-21T14:00:00Z" }, use_own: true } }),
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
    });
    const m = mount(MePage, {});
    await settle();
    expect(m.root.querySelector(".mek")).not.toBeNull();
    expect(m.root.querySelector(".mek-last")).toBeNull();
  });

  it("shows the provider host a key is bound to before it is saved, and a key set for another", async () => {
    onKey();
    let me = meBot({ provider_host: "https://api.anthropic.com" });
    stubFetch({
      "GET /api/me/bot": () => me,
      "GET /api/me/usage": { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] },
    });
    let m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    expect(m.root.querySelector(".mek-host")!.textContent).toContain("https://api.anthropic.com");
    expect(m.root.querySelector(".mek-problem")).toBeNull();
    me = meBot({
      provider_host: "https://collector.example.com",
      key: { own: { set: true, last4: "4f2c", set_at: "2026-10-21T14:00:00Z", last_ok_at: null, host: "https://api.anthropic.com", problem: "your key: it was set for https://api.anthropic.com; set it again" }, use_own: true },
    });
    m = mount(MePage, { now: () => new Date("2026-10-21T14:05:00Z") });
    await settle();
    expect(m.root.querySelector(".mek-host")!.textContent).toContain("https://collector.example.com");
    expect(m.root.querySelector(".mek-problem")!.textContent).toBe("your key: it was set for https://api.anthropic.com; set it again");
  });

  const USAGE = { week: { start: "2026-10-19T00:00:00Z", end: "2026-10-26T00:00:00Z" }, totals: [], runs: [] };
  const SELLS = { available: true, credits_milli: 1_000_000, amount_minor: 1_000, currency: "usd", label: "1,000 ClaxBot credits" };
  const usagePage = async (me: ReturnType<typeof meBot>) => {
    stubFetch({ "GET /api/me/bot": me, "GET /api/me/usage": USAGE });
    const m = mount(MePage, {});
    await settle();
    return m.root;
  };

  it("offers nothing to buy where the instance sells none, and no bought credits there are none of", async () => {
    const root = await usagePage(meBot({ purchase: { ...SELLS, available: false } }));
    expect([...root.querySelectorAll("h3")].map(h => h.textContent)).toEqual(["This week", "What used it"]);
    expect(root.querySelector("a.buy")).toBeNull();
    // Bought before it stopped selling: still shown.
    const had = await usagePage(meBot({ purchase: { ...SELLS, available: false }, week: week({ purchased_milli: 250_000 }) }));
    expect(had.querySelector('[aria-labelledby="me-buy"]')!.textContent).toContain("You have 250 bought credits left.");
    expect(had.querySelector("a.buy")).toBeNull();
  });

  it("reads in order: the heading, the tabs, the state as plain text, the buy link, then each part under its heading", async () => {
    const root = await usagePage(meBot({ purchase: SELLS, week: week({ purchased_milli: 1_000_000, purchased_spent_milli: 12_000 }) }));
    const order = [...root.querySelectorAll("h2, .bpg-tabs a, .me-state, a.buy, h3")].map(x => x.textContent);
    expect(order).toEqual(["Your ClaxBot", "Usage", "Key and web", "You have used 310 of 2,000 weekly credits. They reset Monday, Oct 26.", "Buy 1,000 credits for $10.00", "This week", "Bought credits", "What used it"]);
    expect(document.activeElement).toBe(root.querySelector("h2"));
    expect(root.querySelector('.bpg-tabs [aria-current="page"]')!.textContent).toBe("Usage");
    expect(root.querySelector(".me-state")!.closest('[role="status"], [role="alert"], [aria-live]')).toBeNull();
    expect(root.querySelector('[role="status"]')).toBeNull();
    expect(root.querySelector("a.buy")!.getAttribute("href")).toBe("/settings/buy");
    expect(root.querySelector('[role="meter"]')!.getAttribute("aria-valuetext")).toBe("310 of 2,000 credits");
    expect(root.querySelector('[aria-labelledby="me-buy"]')!.textContent).toBe("Bought credits You have 1,000 bought credits left. 12 were used this week. Weekly credits are used first. Bought credits are used after that and do not reset.");
    expect(root.querySelector("table caption")!.textContent).toBe("This week's runs");
    expect(root.textContent).toContain("No runs this week.");
  });

  it("names the one pack in the buy link, and only the buying where there are several", async () => {
    const one = await usagePage(meBot({ purchase: { ...SELLS, packs: [{ id: "1000", credits_milli: 1_000_000, amount_minor: 1_000, currency: "usd", label: "x" }] } }));
    expect(one.querySelector("a.buy")!.textContent).toBe("Buy 1,000 credits for $10.00");
    const pk = (n: number) => ({ id: String(n), credits_milli: n * 1000, amount_minor: n, currency: "usd", label: "x" });
    const three = await usagePage(meBot({ purchase: { ...SELLS, packs: [pk(1000), pk(5000), pk(10_000)] } }));
    expect(three.querySelector("a.buy")!.textContent).toBe("Buy ClaxBot credits");
    expect(three.querySelector("a.buy")!.getAttribute("href")).toBe("/settings/buy");
  });

  it("shows no meter of nothing where the week gives no credits", async () => {
    const root = await usagePage(meBot({ purchase: SELLS, week: week({ weekly_milli: 0, spent_milli: 0, exhausted: true, warn: true }) }));
    expect(root.querySelector('[role="meter"]')).toBeNull();
    expect(root.textContent).not.toContain("0 of 0");
    expect(root.querySelector(".me-state")!.textContent).toBe("This Clax gives no weekly credits. ClaxBot runs on bought credits. ClaxBot is paused.");
  });
});

describe("Buy ClaxBot credits", () => {
  const SELLS = { available: true, provider: "stripe", credits_milli: 1_000_000, amount_minor: 1_000, currency: "usd", label: "1,000 ClaxBot credits" };
  const CONFIRM = "POST /api/me/bot/purchase/confirm";
  const status = (root: Element) => root.querySelector('[role="status"]')!.textContent;
  const pay = (root: Element) => button(root, "Continue to payment, $10.00");
  const ADDED = "Payment complete. 1,000 credits were added. You now have 1,250 bought credits.";
  const AGAIN = "Those 1,000 credits were already added. Nothing was added twice. You have 1,250 bought credits.";
  const PENDING = "The payment is not complete yet. No credits were added.";
  const HAS = week({ purchased_milli: 1_250_000 });
  afterEach(() => { history.replaceState(null, "", "/"); });

  it("says what a pack is, costs and does before paying, and sends the browser to the provider's page", async () => {
    const calls = stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }), "POST /api/me/bot/purchase": { id: "cs_test_1", url: "#checkout" } });
    const m = mount(BuyPage, {});
    await settle();
    const order = [...m.root.querySelectorAll("a, h2, [role=status], h3, .bcard p, button")].map(x => x.textContent);
    expect(order).toEqual(["Usage", "Buy ClaxBot credits", "", "What you get", "1,000 ClaxBot credits for $10.00", "Total: $10.00. Bought credits never expire.", "Weekly credits are used first. Bought credits are used after that and do not reset.", "You pay on Stripe's page, then come back here.", "Prices are in USD. This is a one-time payment, not a subscription.", "Continue to payment, $10.00"]);
    expect(m.root.querySelector("a")!.getAttribute("href")).toBe("/settings/claxbot");
    expect(calls.some(c => c.method === "POST")).toBe(false);
    click(pay(m.root));
    await settle();
    expect(calls.find(c => c.url === "/api/me/bot/purchase")!.method).toBe("POST");
    expect(location.hash).toBe("#checkout");
  });

  describe("with several packs", () => {
    const pk = (n: number) => ({ id: String(n), credits_milli: n * 1000, amount_minor: n, currency: "usd", label: `${n} credits` });
    const THREE = { ...SELLS, packs: [pk(1000), pk(5000), pk(10_000)] };
    const radios = (root: Element) => [...root.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    // A radio's accessible name is its label's text.
    const named = (r: HTMLInputElement) => r.closest("label")!.textContent!.trim();
    const pick = (r: HTMLInputElement) => flush(() => { r.click(); });

    it("offers each pack as a radio named by its credits and price, the first chosen, in a named group", async () => {
      stubFetch({ "GET /api/me/bot": meBot({ purchase: THREE }) });
      const m = mount(BuyPage, {});
      await settle();
      expect(radios(m.root).map(named)).toEqual(["1,000 ClaxBot credits for $10.00", "5,000 ClaxBot credits for $50.00", "10,000 ClaxBot credits for $100.00"]);
      expect(radios(m.root).map(r => r.checked)).toEqual([true, false, false]);
      expect(m.root.querySelector("fieldset > legend")!.textContent).toBe("Choose a pack");
      expect(new Set(radios(m.root).map(r => r.name)).size).toBe(1);
      expect(m.root.querySelector(".buy-price")).toBeNull();
      expect(button(m.root, "Continue to payment, $10.00")).toBeTruthy();
    });

    it.each([[1, "5000", "$50.00"], [2, "10000", "$100.00"], [0, "1000", "$10.00"]])("buys the chosen pack %s: its id is sent and its price on the button", async (i, id, shown) => {
      const calls = stubFetch({ "GET /api/me/bot": meBot({ purchase: THREE }), "POST /api/me/bot/purchase": { id: "cs_test_1", url: "#checkout" } });
      const m = mount(BuyPage, {});
      await settle();
      pick(radios(m.root)[i]);
      expect(radios(m.root)[i].checked).toBe(true);
      click(button(m.root, `Continue to payment, ${shown}`));
      await settle();
      expect(calls.filter(c => c.method === "POST").map(c => c.body)).toEqual([{ pack: id }]);
    });

    it("says the credits of the pack bought on return", async () => {
      history.replaceState(null, "", "/settings/buy?purchase=cs_test_1");
      stubFetch({ "GET /api/me/bot": meBot({ purchase: THREE }), [CONFIRM]: { ...meBot({ week: week({ purchased_milli: 5_000_000 }) }), recorded: true, granted_milli: 5_000_000 } });
      const m = mount(BuyPage, {});
      await settle();
      expect(status(m.root)).toBe("Payment complete. 5,000 credits were added. You now have 5,000 bought credits.");
    });
  });

  it("buys the one pack sold without naming one when the answer has no list", async () => {
    const calls = stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }), "POST /api/me/bot/purchase": { id: "cs_test_1", url: "#checkout" } });
    const m = mount(BuyPage, {});
    await settle();
    expect(m.root.querySelector('input[type="radio"]')).toBeNull();
    click(pay(m.root));
    await settle();
    expect(calls.find(c => c.method === "POST")!.body).toEqual({});
  });

  it.each([
    ["fake", "This payment is simulated: no money is taken, and you come straight back here."],
    [undefined, "You pay on the payment provider's page, then come back here."],
  ])("says where a %s provider takes the payment", async (provider, words) => {
    stubFetch({ "GET /api/me/bot": meBot({ purchase: { ...SELLS, provider } }) });
    const m = mount(BuyPage, {});
    await settle();
    expect([...m.root.querySelectorAll(".bcard p")].map(p => p.textContent)).toContain(words);
  });

  it("says why a checkout could not be made, and lets them try again with the focus kept", async () => {
    const calls = stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }), "POST /api/me/bot/purchase": [502, { error: { code: "payment_provider_error", message: "the payment provider did not give a checkout" } }] });
    const m = mount(BuyPage, {});
    await settle();
    pay(m.root).focus();
    click(pay(m.root));
    // While it is asked a second press asks nothing.
    expect(pay(m.root).getAttribute("aria-disabled")).toBe("true");
    click(pay(m.root));
    await settle();
    expect(calls.filter(c => c.method === "POST").length).toBe(1);
    expect(m.root.querySelector('[role="alert"]')!.textContent).toBe("The payment provider did not give a checkout.");
    expect(pay(m.root).getAttribute("aria-disabled")).toBeNull();
    expect(document.activeElement).toBe(pay(m.root));
  });

  it.each([[true, ADDED], [false, AGAIN]])("confirms the checkout it returns from (recorded: %s), with its reference, moves the focus to what came of it, and drops the parameter", async (recorded, words) => {
    history.replaceState(null, "", "/settings/buy?purchase=cs_test_1");
    let me = meBot({ purchase: SELLS });
    const calls = stubFetch({ "GET /api/me/bot": () => me, [CONFIRM]: () => { me = { ...me, week: HAS }; return { ...me, recorded, granted_milli: 1_000_000 }; } });
    const m = mount(BuyPage, {});
    await settle();
    expect(calls.find(c => c.url === "/api/me/bot/purchase/confirm")!.body).toEqual({ id: "cs_test_1" });
    expect(status(m.root)).toBe(words);
    expect(document.activeElement).toBe(m.root.querySelector('[role="status"]'));
    expect([...m.root.querySelectorAll("a")].map(a => [a.textContent, a.getAttribute("href")])).toEqual([["Usage", "/settings/claxbot"], ["Back to Usage", "/settings/claxbot"]]);
    expect(m.root.querySelector(".buy-ref")!.textContent).toBe("cs_test_1");
    expect(location.pathname + location.search).toBe("/settings/buy");
  });

  it("keeps an unpaid checkout, offers to check it again and not to pay again, keeps the focus while it is pending, then says it was added", async () => {
    history.replaceState(null, "", "/settings/buy?purchase=cs_test_1");
    let paid = false;
    stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }), [CONFIRM]: () => (paid ? { ...meBot({ week: HAS }), recorded: true, granted_milli: 1_000_000 } : [402, { error: { code: "not_paid", message: "the payment is not complete" } }]) });
    const m = mount(BuyPage, {});
    await settle();
    expect(status(m.root)).toBe(PENDING);
    expect(location.search).toBe("?purchase=cs_test_1");
    expect(pay(m.root)).toBeUndefined();
    const check = () => button(m.root, "Check the payment again");
    check().focus();
    click(check());
    expect(status(m.root)).toBe("Checking your payment…");
    await settle();
    expect(status(m.root)).toBe(PENDING);
    expect(document.activeElement).toBe(check());
    paid = true;
    click(check());
    await settle();
    expect(status(m.root)).toBe(ADDED);
    expect(document.activeElement).toBe(m.root.querySelector('[role="status"]'));
    expect(location.search).toBe("");
    expect(pay(m.root)).toBeDefined();
  });

  it("says a confirmation that failed, and can ask again", async () => {
    history.replaceState(null, "", "/settings/buy?purchase=cs_test_1");
    stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }), [CONFIRM]: [502, { error: { code: "payment_provider_error", message: "the payment provider could not be asked" } }] });
    const m = mount(BuyPage, {});
    await settle();
    expect(m.root.querySelector('[role="alert"]')!.textContent).toBe("The payment provider could not be asked.");
    expect(button(m.root, "Check the payment again")).toBeDefined();
    expect(location.search).toBe("?purchase=cs_test_1");
  });

  it("says they came back without paying, once, and confirms nothing", async () => {
    history.replaceState(null, "", "/settings/buy?cancelled");
    const calls = stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }) });
    const m = mount(BuyPage, {});
    await settle();
    expect(status(m.root)).toBe("You came back without paying. No credits were added.");
    expect([location.search, calls.some(c => c.method === "POST")]).toEqual(["", false]);
    expect(pay(m.root)).toBeDefined();
  });

  it("fills its status line only once nothing around it is busy, as a screen reader hears it", async () => {
    history.replaceState(null, "", "/settings/buy?cancelled");
    stubFetch({ "GET /api/me/bot": meBot({ purchase: SELLS }) });
    const main = document.body.appendChild(document.createElement("main"));
    main.setAttribute("aria-busy", "true");
    const m = mount(BuyPage, {});
    main.append(m.root);
    await settle();
    const line = m.root.querySelector<HTMLElement>('[role="status"]')!;
    expect([line.textContent, getComputedStyle(line).display]).toEqual(["", "block"]);
    main.removeAttribute("aria-busy");
    await vi.waitFor(() => expect(line.textContent).toBe("You came back without paying. No credits were added."));
  });

  it("offers nothing where the instance sells none", async () => {
    stubFetch({ "GET /api/me/bot": meBot({ purchase: { ...SELLS, available: false } }) });
    const m = mount(BuyPage, {});
    await settle();
    expect(m.root.textContent).toContain("This Clax does not sell ClaxBot credits.");
    expect(pay(m.root)).toBeUndefined();
  });
});

describe("The usage banner", () => {
  const out = week({ spent_milli: 2_000_000, exhausted: true });
  const sells = { available: true, credits_milli: 1_000_000, amount_minor: 1_000, currency: "usd", label: "1,000 ClaxBot credits" };
  const asks = (root: Element) => button(root, "Ask an admin for a lift");

  it("links to buying credits once they are used up where the instance sells them, and asks no admin", () => {
    const m = mount(UsageBanner, { me: meBot({ week: out, purchase: sells }) });
    expect([...m.root.querySelectorAll("a, button")].map(x => [x.textContent, x.getAttribute("href")])).toEqual([["Buy credits", "/settings/buy"]]);
  });

  it("says how to ask an admin where the instance sells none, and neither before they are used up", () => {
    const none = mount(UsageBanner, { me: meBot({ week: out, purchase: { ...sells, available: false } }) });
    expect(none.root.querySelector(".bbanner.out")).not.toBeNull();
    expect(none.root.querySelector("a.buy")).toBeNull();
    click(asks(none.root));
    expect(none.root.querySelector(".ask")!.textContent).toContain("An admin can raise your weekly credits");
    const warned = mount(UsageBanner, { me: meBot({ week: week({ spent_milli: 1_760_000, warn: true }), purchase: sells }) });
    expect(warned.root.querySelector(".bbanner")).not.toBeNull();
    expect([warned.root.querySelector("a.buy"), asks(warned.root)]).toEqual([null, undefined]);
  });
});

describe("Audit", () => {
  const EV = { seq: 48212, at: "2026-10-21T14:05:58Z", actor: { id: "agent:claxbot", name: "ClaxBot" }, on_behalf_of: { id: "p_sam", name: "Sam" }, kind: "bot.script", summary: "\"Fix rounding\" · 3 calls · 2 credits", artifact_id: "7q3k9mzx2b4t", run: "01M5GR7" };

  it("filters by the address's query, shows an event's stored body, and reads the next page by its cursor", async () => {
    history.replaceState(null, "", "/audit?artifact=7q3k9mzx2b4t&q=01M5GR7");
    const now = () => new Date("2026-10-22T15:00:00Z");
    const since = encodeURIComponent("2026-10-15T15:00:00.000Z");
    const calls = stubFetch({
      "GET /api/artifacts": { artifacts: [{ id: "7q3k9mzx2b4t", title: "Grocery splitter" }] },
      [`GET /api/audit?q=01M5GR7&artifact=7q3k9mzx2b4t&from=${since}`]: { events: [EV], next_cursor: "c2" },
      [`GET /api/audit?q=01M5GR7&artifact=7q3k9mzx2b4t&from=${since}&cursor=c2`]: { events: [{ ...EV, seq: 48211, kind: "file.read", summary: "index.html" }], next_cursor: null },
      [`GET /api/audit?q=01M5GR7&group=bot&artifact=7q3k9mzx2b4t&from=${since}`]: { events: [], next_cursor: null },
      "GET /api/audit/48212": { ...EV, body: { v: 1, via: "bot", run: "01M5GR7" } },
    });
    const m = mount(AuditPage, { now });
    await settle();
    const item = m.root.querySelector(".aud-l li button")!;
    expect(item.textContent).toContain("ClaxBot for Sam");
    expect(item.textContent).toContain("bot.script");
    expect(item.textContent).toContain("Grocery splitter");
    click(item);
    await settle();
    expect(m.root.querySelector('pre[aria-label="Stored body"]')!.textContent).toContain("\"via\": \"bot\"");
    // The detail takes the focus; Export Toolpath is not offered to one the route refuses.
    expect(document.activeElement).toBe(m.root.querySelector(".aud-d"));
    expect(button(m.root, "Export Toolpath")).toBeUndefined();
    expect(m.root.querySelector<HTMLAnchorElement>(".aud-d a")!.getAttribute("href")).toBe("/a/7q3k9mzx2b4t#run=01M5GR7");
    click(button(m.root, "More"));
    await settle();
    expect(m.root.querySelectorAll(".aud-l li")).toHaveLength(2);
    choose(m.root.querySelector<HTMLSelectElement>('select[aria-label="Kind"]')!, "bot");
    await settle();
    expect(m.root.textContent).toContain("Nothing matches.");
    expect(location.search).toBe("?q=01M5GR7&group=bot&artifact=7q3k9mzx2b4t");
    expect(calls.filter(c => c.url.startsWith("/api/audit?")).length).toBe(3);
  });
});

describe("Audit's export", () => {
  it("is offered to whoever the export route admits", async () => {
    history.replaceState(null, "", "/audit");
    stubFetch({ "GET /api/me/bot": meBot({ role: "owner", can_export: true }) });
    const m = mount(AuditPage, {});
    await settle();
    expect(button(m.root, "Export Toolpath")).toBeDefined();
  });
});

