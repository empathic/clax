import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dispatchTrusted } from "../../bridge/test/trusted";
import type { MeBot, MePurchase, Week } from "./bot/api";
import BuyPage from "./bot/BuyPage.svelte";
import { meBot, week } from "./bot/fixtures";
import { forget } from "./bot/me";
import MePage from "./bot/MePage.svelte";
import UsageBanner from "./bot/UsageBanner.svelte";
import { settle, stubFetch } from "./people/fixtures";
import cases from "./purchase-states-cases.json";
import { flush, mount } from "./test/svelte";

// Buying ClaxBot's credits as the shell's state machines, declared in
// purchase-states-cases.json with the server's, which
// crates/clax-server/tests/api_claxbot_pay_states.rs checks. Each scenario
// records the state on screen before and after each step; what they took
// must be what is declared, edge for edge.

type Machine = { states: Record<string, string>; edges: string[] };
/** The edges taken, each with the tests that took it. */
type Taken = Map<string, Set<string>>;

const take = (taken: Taken, by: string, from: string, event: string, answer: string, to: string) => {
  const edge = [from, event, answer, to].join(" | ");
  taken.set(edge, (taken.get(edge) ?? new Set()).add(by));
};

const sorted = (names: Iterable<string>) => [...names].sort().join(", ");

/** What is wrong between `m` and what was taken: nothing, when each is the other. */
function wrong(m: Machine, taken: Taken): string[] {
  const out: string[] = [];
  const declared = new Map<string, string>();
  const reached = new Set<string>();
  for (const e of m.edges) {
    const [from, event, answer, to, by] = e.split(" | ");
    for (const s of [from, to]) if (!(s in m.states)) out.push(`no state ${s} is declared: ${e}`);
    const edge = [from, event, answer, to].join(" | ");
    if (declared.has(edge)) out.push(`declared twice: ${e}`);
    declared.set(edge, sorted(by.split(", ")));
  }
  for (const [e, by] of declared) {
    const t = taken.get(e);
    if (!t) out.push(`no test takes: ${e}`);
    else if (sorted(t) !== by) out.push(`taken by ${sorted(t)}, not ${by}: ${e}`);
  }
  for (const e of taken.keys()) {
    if (!declared.has(e)) out.push(`taken and not declared: ${e}`);
    const [from, , , to] = e.split(" | ");
    reached.add(from).add(to);
  }
  for (const s of Object.keys(m.states)) if (!reached.has(s)) out.push(`no test reaches ${s}`);
  return out;
}

/** `m` is what was taken; and the check can fail, with any one scenario's
 * steps gone, any one edge undeclared, or a state nothing reaches. */
function check(m: Machine, taken: Taken) {
  expect(wrong(m, taken)).toEqual([]);
  const scenarios = new Set([...taken.values()].flatMap(by => [...by]));
  for (const gone of scenarios) {
    const less: Taken = new Map([...taken].map(([e, by]) => [e, new Set([...by].filter(b => b !== gone))]));
    for (const [e, by] of less) if (!by.size) less.delete(e);
    expect(wrong(m, less), `without ${gone}`).not.toEqual([]);
  }
  for (const gone of m.edges) expect(wrong({ ...m, edges: m.edges.filter(e => e !== gone) }, taken), `without ${gone}`).not.toEqual([]);
  expect(wrong({ ...m, states: { ...m.states, reached_by_nothing: "" } }, taken)).toEqual(["no test reaches reached_by_nothing"]);
}

const click = (el: Element) => flush(() => { dispatchTrusted(el, new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 })); });
const SELLS: MePurchase = { available: true, credits_milli: 1_000_000, amount_minor: 1_000, currency: "usd", label: "1,000 ClaxBot credits" };
const NONE: MePurchase = { ...SELLS, available: false };

beforeEach(() => { forget(); history.replaceState(null, "", "/settings/buy"); });
afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

// The page.

const button = (root: Element, text: string) => [...root.querySelectorAll("button")].find(b => b.textContent!.startsWith(text));

/** The state on screen, by what is said and what can be pressed. */
function page(root: Element): string {
  const said = root.querySelector(".buy-said")!.textContent!;
  const alert = root.querySelector('[role="alert"]');
  const again = button(root, "Check the payment again");
  const pay = button(root, "Continue to payment");
  const busy = (b: Element) => b.getAttribute("aria-disabled") === "true";
  if (again) {
    // Nothing to pay with until it is settled.
    expect(pay).toBeUndefined();
    if (busy(again)) return said === "Checking your payment…" ? "confirming" : "returned";
    if (alert) { expect(said).toBe(""); return "confirm_failed"; }
    expect(said).toBe("The payment is not complete yet. No credits were added.");
    return "not_complete";
  }
  if (pay) {
    if (busy(pay)) return location.hash === "#checkout" ? "at_provider" : "making";
    if (alert) return "make_failed";
    if (said.startsWith("Payment complete. 1,000 credits were added. You now have 1,000 bought credits.")) return "added";
    if (said === "Those 1,000 credits were already added. Nothing was added twice. You have 1,000 bought credits.") return "already_added";
    if (said === "You came back without paying. No credits were added.") return "cancelled";
    expect(said).toBe("");
    return "selling";
  }
  if (root.textContent!.includes("This Clax does not sell ClaxBot credits.")) return "not_selling";
  if (root.textContent!.includes("Your ClaxBot could not be read.")) return "unreadable";
  expect(said).toBe("");
  return "loading";
}

/** One page, whose every request waits for the test to answer it. */
class Visit {
  pending: { at: string; answer: (r: Response) => void }[] = [];
  asked: string[] = [];
  root: HTMLElement;
  readonly unmount: () => void;

  constructor(readonly taken: Taken, readonly by: string, address: string) {
    forget();
    history.replaceState(null, "", address);
    vi.stubGlobal("fetch", vi.fn((url: string, init?: RequestInit) => new Promise<Response>(answer => {
      const at = `${init?.method ?? "GET"} ${url}`;
      // The shell's token: this browser holds none.
      if (!url.startsWith("/api/me/")) { answer(new Response("{}", { status: 404 })); return; }
      this.asked.push(at);
      this.pending.push({ at, answer });
    })));
    const m = mount(BuyPage, {});
    this.root = m.root;
    this.unmount = m.unmount;
  }
  async step(event: string, answer: string, how: () => void | Promise<void>) {
    const from = page(this.root);
    await how();
    await settle();
    take(this.taken, this.by, from, event, answer, page(this.root));
  }
  async answer(at: string, body: unknown, status = 200) {
    await settle();
    const i = this.pending.findIndex(p => p.at === at);
    expect(i, `${at} was asked`).toBeGreaterThanOrEqual(0);
    this.pending.splice(i, 1)[0].answer(new Response(JSON.stringify(body), { status }));
    await settle();
  }
  read = (me: MeBot = meBot({ purchase: SELLS })) => this.answer("GET /api/me/bot", me);
  press(what: string) { click(button(this.root, what)!); }
  pay = () => this.step("Continue to payment", "-", () => this.press("Continue to payment"));
  again = () => this.step("Check the payment again", "-", () => this.press("Check the payment again"));
  refuse = (at: string, status: number, code: string) => this.answer(at, { error: { code, message: `refused as ${code}` } }, status);
  /** Answered as `recorded`; the page then reads the balance again. */
  confirmed = async (recorded: boolean) => {
    const w: Week = week({ purchased_milli: 1_000_000 });
    await this.answer(CONFIRM, { recorded, granted_milli: 1_000_000, week: w });
    await this.read(meBot({ purchase: SELLS, week: w }));
    expect(location.search).toBe("");
  };
}
const MAKE = "POST /api/me/bot/purchase";
const CONFIRM = "POST /api/me/bot/purchase/confirm";
const BACK = "/settings/buy?purchase=cs_test_1";
const pageTaken: Taken = new Map();

describe("the page", () => {
  const visit = (by: string, address = "/settings/buy") => new Visit(pageTaken, by, address);

  it("buys", async () => {
    const v = visit("buys");
    await v.step("read, sells", "-", () => v.read());
    await v.pay();
    await v.step("Continue to payment", "asks nothing", () => v.press("Continue to payment"));
    expect(v.asked.filter(a => a === MAKE).length).toBe(1);
    await v.step("answered", "-", () => v.answer(MAKE, { id: "cs_test_1", url: "#checkout" }));
    await v.step("browser's Back", "-", () => {
      history.replaceState(null, "", "/settings/buy");
      const e = new Event("pageshow");
      Object.defineProperty(e, "persisted", { value: true });
      dispatchEvent(e);
    });
  });

  it("has nothing to sell", async () => {
    const v = visit("has_nothing_to_sell");
    await v.step("read, sells nothing", "-", () => v.read(meBot({ purchase: NONE })));
  });

  it("cannot be read", async () => {
    const v = visit("cannot_be_read");
    await v.step("read fails", "-", () => v.refuse("GET /api/me/bot", 500, "internal"));
  });

  it("cannot make a checkout", async () => {
    const v = visit("cannot_make_a_checkout");
    await v.read();
    await v.pay();
    await v.step("refused", "payment_provider_error", () => v.refuse(MAKE, 502, "payment_provider_error"));
    expect(v.root.querySelector('[role="alert"]')!.textContent).toBe("Refused as payment_provider_error.");
    await v.pay();
  });

  it("comes back without paying", async () => {
    const v = visit("comes_back_without_paying", "/settings/buy?cancelled");
    await v.step("read, back without paying", "-", () => v.read());
    expect([location.search, v.asked.includes(CONFIRM)]).toEqual(["", false]);
    await v.pay();
    await v.step("answered", "-", () => v.answer(MAKE, { id: "cs_test_2", url: "#checkout" }));
  });

  it("comes back paid", async () => {
    const v = visit("comes_back_paid", BACK);
    await v.step("read", "-", () => v.read());
    await v.step("answered, recorded", "200", () => v.confirmed(true));
    await v.pay();
  });

  it("comes back again", async () => {
    const v = visit("comes_back_again", BACK);
    await v.step("read", "-", () => v.read());
    await v.step("answered, already recorded", "200", () => v.confirmed(false));
    await v.pay();
  });

  it("is not paid yet", async () => {
    const v = visit("is_not_paid_yet", BACK);
    await v.step("read", "-", () => v.read());
    await v.step("answered, not paid", "402 not_paid", () => v.refuse(CONFIRM, 402, "not_paid"));
    expect(location.search).toBe("?purchase=cs_test_1");
    const from = page(v.root);
    v.unmount();
    const w = visit("is_not_paid_yet", location.pathname + location.search);
    await settle();
    take(pageTaken, "is_not_paid_yet", from, "reload", "-", page(w.root));
    await w.step("read", "-", () => w.read());
    await w.step("answered, not paid", "402 not_paid", () => w.refuse(CONFIRM, 402, "not_paid"));
    await w.again();
    await w.step("answered, recorded", "200", () => w.confirmed(true));
  });

  it("cannot confirm", async () => {
    const by = "cannot_confirm";
    let v = visit(by, BACK);
    await v.step("read fails", "-", () => v.refuse("GET /api/me/bot", 500, "internal"));
    for (const [status, code] of [[502, "payment_provider_error"], [403, "not_yours"], [400, "order_mismatch"], [400, "unknown_order"], [503, "payments_not_configured"], [401, "no_credential"]] as const) {
      await v.step("refused", code, () => v.refuse(CONFIRM, status, code));
      expect(v.root.querySelector('[role="alert"]')!.textContent).toBe(`Refused as ${code}.`);
      // A paid buyer refused has a way on: the reference, and who to give it to.
      expect(v.root.querySelector(".buy-ref")!.parentElement!.textContent).toContain("give this reference to the owner of this Clax");
      expect(location.search).toBe("?purchase=cs_test_1");
      await v.again();
    }
    await v.step("refused", "payment_provider_error", () => v.refuse(CONFIRM, 502, "payment_provider_error"));
    const from = page(v.root);
    v.unmount();
    v = visit(by, location.pathname + location.search);
    await settle();
    take(pageTaken, by, from, "reload", "-", page(v.root));
    await v.step("read", "-", () => v.read());
    await v.step("answered, recorded", "200", () => v.confirmed(true));
  });

  it("is in each declared state, by each declared edge and no other", () => check(cases.page, pageTaken));
});

// The banner.

const all = week({ spent_milli: 2_000_000, warn: true, exhausted: true });
const most = week({ spent_milli: 1_720_000, warn: true });
const bought = (w: Week): Week => ({ ...w, warn: false, exhausted: false, purchased_milli: 500_000 });
const noWeekly = week({ weekly_milli: 0, spent_milli: 0, exhausted: true });

function bannerState(root: Element): string {
  const b = root.querySelector(".bbanner");
  if (!b) return "none";
  const text = b.textContent!;
  const buy = b.querySelector('a.buy[href="/settings/buy"]');
  const ask = button(b, "Ask an admin for a lift");
  if (b.getAttribute("role") === "status") {
    expect([buy, ask]).toEqual([null, undefined]);
    expect(text).toContain("of your 2,000 credits this week.");
    return text.includes("Your limit is not enforced") ? "warned_unenforced" : "warned";
  }
  expect(b.getAttribute("role")).toBe("alert");
  // One way on, never both.
  expect(!!buy).toBe(!ask);
  if (text.includes("This Clax gives no weekly credits.")) return buy ? "no_weekly_buy" : "no_weekly_ask";
  expect(text).toContain("This week's credits are used up.");
  if (buy) return "out_buy";
  const open = !!b.querySelector("#bbanner-ask");
  expect(ask!.getAttribute("aria-expanded")).toBe(String(open));
  return open ? "asking" : "out_ask";
}

describe("the banner", () => {
  const taken: Taken = new Map();
  const at = (w: Week, purchase: MePurchase, o: Partial<MeBot> = {}) => meBot({ week: w, purchase, ...o });

  it("follows the week", () => {
    const by = "banner_follows_the_week";
    const follow = (first: MeBot, ...then: [string, MeBot][]) => {
      const m = mount(UsageBanner, { me: first as MeBot | null });
      for (const [event, me] of then) {
        const from = bannerState(m.root);
        m.update({ me });
        take(taken, by, from, event, "-", bannerState(m.root));
      }
      m.unmount();
    };
    const quiet = at(week(), SELLS);
    follow(quiet, ["80 percent used", at(most, SELLS)], ["credits bought", at(bought(most), SELLS)]);
    follow(quiet, ["80 percent used, not enforced", at(most, SELLS, { unenforced: true })]);
    follow(quiet, ["80 percent used, not enforced", at(all, SELLS, { unenforced: true })]);
    follow(at(most, SELLS), ["all used, sells", at(all, SELLS)], ["credits bought", at(bought(all), SELLS)], ["the bought credits are used too", at(all, SELLS)], ["the week resets", quiet]);
    follow(at(most, NONE), ["all used, sells nothing", at(all, NONE)], ["an admin raises the limit", at(week({ weekly_milli: 4_000_000, lift_milli: 2_000_000, spent_milli: 2_000_000 }), NONE)]);
    follow(quiet, ["no weekly credits, sells", at(noWeekly, SELLS)], ["credits bought", at(bought(noWeekly), SELLS)]);
    follow(quiet, ["no weekly credits, sells nothing", at(noWeekly, NONE)]);
  });

  it("asks", () => {
    const m = mount(UsageBanner, { me: at(all, NONE) as MeBot | null });
    for (let i = 0; i < 2; i++) {
      const from = bannerState(m.root);
      click(button(m.root, "Ask an admin for a lift")!);
      take(taken, "banner_asks", from, "Ask an admin", "-", bannerState(m.root));
    }
  });

  it("is in each declared state, by each declared edge and no other", () => check(cases.banner, taken));
});

// What Your ClaxBot's Usage leads with.

const RESET = "Weekly credits reset Monday, Oct 26.";
const USED = (n: string) => `You have used ${n} 2,000 weekly credits. They reset Monday, Oct 26.`;
const LEADS: Record<string, string> = {
  off: "ClaxBot is not turned on for you. An admin can turn it on.",
  fresh: USED("none of your"),
  partly: USED("310 of"),
  warned: `${USED("1,720 of")} ClaxBot keeps working until you reach 2,000.`,
  paused_buy: `ClaxBot is paused: this week's credits are used and you have no bought credits. ${RESET}`,
  paused_ask: `ClaxBot is paused: this week's credits are used. ${RESET} An admin can raise your weekly credits.`,
  drawing: "This week's 2,000 credits are used. ClaxBot is now using your 500 bought credits.",
  unenforced: `${USED("2,000 of")} Your limit is not enforced.`,
  no_weekly_paused: "This Clax gives no weekly credits. ClaxBot runs on bought credits. ClaxBot is paused.",
  no_weekly_bought: "This Clax gives no weekly credits. ClaxBot runs on bought credits.",
};

describe("Your ClaxBot, Usage", () => {
  it("follows the week", async () => {
    const taken: Taken = new Map();
    const by = "usage_follows_the_week";
    const follow = async (first: MeBot, ...then: [string, MeBot][]) => {
      const state = async (me: MeBot) => {
        forget();
        stubFetch({ "GET /api/me/bot": me, "GET /api/me/usage": { week: me.week, runs: [], totals: [] } });
        const m = mount(MePage, {});
        await settle();
        const said = m.root.querySelector(".me-state")!.textContent!;
        m.unmount();
        const found = Object.keys(LEADS).find(s => LEADS[s] === said);
        expect(found, said).toBeDefined();
        return found!;
      };
      let from = await state(first);
      for (const [event, me] of then) {
        const to = await state(me);
        take(taken, by, from, event, "-", to);
        from = to;
      }
    };
    const sold = (w: Week, o: Partial<MeBot> = {}) => meBot({ week: w, purchase: SELLS, ...o });
    const fresh = sold(week({ spent_milli: 0 }));
    await follow(sold(week({ spent_milli: 0 }), { enabled: false, available: false, unavailable_reason: "no_flag" }), ["turned on", fresh], ["a run", sold(week())], ["80 percent used", sold(most)],
      ["all used, sells", sold(all)], ["credits bought", sold(bought(all))], ["the bought credits are used too", sold(all)], ["the week resets", fresh],
      ["no weekly credits", sold(noWeekly)], ["credits bought", sold(bought(noWeekly))]);
    await follow(meBot({ week: most, purchase: NONE }), ["all used, sells nothing", meBot({ week: all, purchase: NONE })], ["not enforced", meBot({ week: all, purchase: NONE, unenforced: true })]);
    expect(sorted(Object.keys(cases.usage.states))).toBe(sorted(Object.keys(LEADS)));
    check(cases.usage, taken);
  });
});
