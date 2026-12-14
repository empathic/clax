import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import AdminPage from "./bot/AdminPage.svelte";
import type { Week } from "./bot/api";
import BuyPage from "./bot/BuyPage.svelte";
import { meBot } from "./bot/fixtures";
import { forget } from "./bot/me";
import MePage from "./bot/MePage.svelte";
import { banner, credits, meterText, meterWords } from "./bot/meter";
import { usageState } from "./bot/model";
import UsageBanner from "./bot/UsageBanner.svelte";
import { settle, stubFetch } from "./people/fixtures";
import { mount } from "./test/svelte";
import cases from "./usage-seed-cases.json";

// The demonstration's made-up usage, as the API answers it
// (crates/clax-server/tests/api_claxbot_usage_seed.rs, which checks that
// each answer is the sum of the rows charged): every screen that says a
// number of it says the same one.

const weeks = cases.weeks as Record<string, Week>;
const me = (name: string) => meBot({ week: weeks[name], purchase: cases.me.purchase });
const add = (xs: { credits_milli: number }[]) => xs.reduce((n, x) => n + x.credits_milli, 0);
const shown = (root: Element, at: string) => [...root.querySelectorAll(at)].map(x => Number(/([\d,.]+)/.exec(x.textContent ?? "")![1].replaceAll(",", "")));
const total = (ns: number[]) => Math.round(ns.reduce((a, b) => a + b, 0) * 1000);

beforeEach(() => { forget(); history.replaceState(null, "", "/settings/claxbot"); });
afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

describe("the demonstration's usage", () => {
  it("is one number in the header, the banner, Your ClaxBot, its lines, its runs and the admins' page", async () => {
    const spent = cases.me.week.spent_milli;
    expect(add(cases.usage.runs)).toBe(spent);
    expect(add(cases.usage.totals)).toBe(spent);
    expect(credits(spent)).toBe("2,000");
    expect(meterText(me("*owner"))).toBe("2,000 of 2,000 credits");
    expect(meterWords(me("*owner")).label).toBe("ClaxBot: 2,000 of 2,000 credits used this week");
    const b = mount(UsageBanner, { me: me("*owner") });
    expect(b.root.querySelector("p")!.textContent).toContain("You've used 2,000 of 2,000 credits.");
    expect(b.root.querySelector("a")!.textContent).toBe("Buy credits");

    stubFetch({ "GET /api/me/bot": me("*owner"), "GET /api/me/usage": cases.usage });
    const m = mount(MePage, {});
    await settle();
    expect(m.root.querySelector(".me-state")!.textContent).toBe(usageState(me("*owner")));
    expect(m.root.querySelector(".mew b")!.textContent).toBe("2,000 of 2,000 credits");
    expect(total(shown(m.root, ".me-lines b"))).toBeCloseTo(spent, -2);
    expect(total(shown(m.root, ".mer tbody td:last-child"))).toBe(spent);
    expect(m.root.querySelectorAll(".mer tbody tr").length).toBe(8);

    const owner = cases.admin.by_person.find(p => p.person === "*owner")!;
    expect(owner.credits_milli).toBe(spent);
    expect(owner.runs).toBe(8);
  });

  it("is the same number for each person on the admins' page as on their own", async () => {
    for (const [name, w] of Object.entries(weeks)) {
      const p = cases.admin.by_person.find(x => x.person === name);
      expect(p?.credits_milli ?? 0, name).toBe(w.spent_milli + (w.purchased_spent_milli ?? 0));
      expect(p?.free_milli ?? 0, name).toBe(w.spent_milli);
    }
    expect(add(cases.admin.by_person)).toBe(cases.admin.paid_milli + cases.admin.free_milli);
    expect(add(cases.admin.by_line)).toBe(add(cases.admin.by_person));
    stubFetch({ "GET /api/me/bot": { ...me("*owner"), role: "owner" }, "GET /api/admin/usage": cases.admin });
    const m = mount(AdminPage, { tab: "usage" });
    await settle();
    const text = m.root.textContent!;
    for (const p of cases.admin.by_person) expect(text).toContain(credits(p.credits_milli));
    expect(text).toContain("Mock Devon");
  });

  it.each([
    ["*owner", "2,000 of 2,000 credits", "exhausted"],
    ["Mock Avery", "0 of 2,000 credits", undefined],
    ["Mock Blake", "665 of 2,000 credits", undefined],
    ["Mock Casey", "1,720 of 2,000 credits", "warn"],
    ["Mock Devon", "690 bought · 2,000 of 2,000 credits", undefined],
  ])("shows where %s stands", (name, meter, kind) => {
    expect(meterText(me(name))).toBe(meter);
    expect(banner(me(name))?.kind).toBe(kind);
  });

  it("says Mock Devon's bought credits as drawn and left", async () => {
    stubFetch({ "GET /api/me/bot": me("Mock Devon"), "GET /api/me/usage": { ...cases.usage, runs: [], totals: [] } });
    const m = mount(MePage, {});
    await settle();
    const text = m.root.querySelector('[aria-labelledby="me-buy"]')!.textContent!;
    expect(text).toContain("You have 690 bought credits left. 310 were used this week.");
  });

  it("offers the owner the pack the Buy page sells", async () => {
    stubFetch({ "GET /api/me/bot": me("*owner") });
    const m = mount(BuyPage, {});
    await settle();
    expect(m.root.querySelector(".buy-price")!.textContent).toBe("1,000 ClaxBot credits for $10.00");
    expect(cases.me.purchase.credits_milli).toBe(1_000_000);
  });
});
