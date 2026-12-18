import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { settle, stubFetch } from "../people/fixtures";
import { mount } from "../test/svelte";
import AdminPaymentsPage from "./AdminPaymentsPage.svelte";
import { meBot } from "./fixtures";
import { forget } from "./me";

beforeEach(() => { forget(); history.replaceState(null, "", "/settings/payments"); });
afterEach(() => { vi.unstubAllGlobals(); document.body.replaceChildren(); });

describe("Admin › Payments", () => {
  const PAYMENTS = {
    orders: [{ id: "ord_1", person: "p_sam", provider: "stripe", provider_ref: "cs_test_1", label: "1,000 credits", at: "2026-12-15", state: "paid", amount_minor: 1000, currency: "usd", credits_milli: 1_000_000 }],
    events: [{ event_id: "evt_1", provider: "stripe", provider_ref: "cs_test_1", kind: "checkout.session.completed", at: "2026-12-15" }],
    purchases: [{ provider: "stripe", provider_ref: "cs_test_1", person: "p_sam", credits_milli: 1_000_000, amount_minor: 1000, currency: "usd", at: "2026-12-15" }],
    balances: [{ person: "p_sam", purchased_milli: 1_000_000, used_milli: 250_000, balance_milli: 750_000 }],
  };
  const rows = (root: Element, id: string) => [...root.querySelectorAll(`section[aria-labelledby=${id}] tbody tr`)].map(r => r.querySelector("td")!.textContent);

  it("is for admins: anyone else is told so and nothing more is asked", async () => {
    const calls = stubFetch({ "GET /api/me/bot": meBot({ role: "member" }) });
    const m = mount(AdminPaymentsPage, {});
    await settle();
    expect(m.root.textContent).toContain("This screen is for the owner and the admins they name");
    expect(calls.some(c => c.url.startsWith("/api/admin"))).toBe(false);
  });

  it("shows orders, payment events, purchases and balances, read-only", async () => {
    const calls = stubFetch({ "GET /api/me/bot": meBot({ role: "admin" }), "GET /api/admin/payments": PAYMENTS });
    const m = mount(AdminPaymentsPage, {});
    await vi.waitFor(() => expect(rows(m.root, "pay-o")).toEqual(["2026-12-15"]));
    expect(m.root.querySelector("h2")!.textContent).toBe("Payments");
    expect(document.title).toBe("Payments · Settings · Clax");
    expect(m.root.querySelector("section[aria-labelledby=pay-e]")!.textContent).toContain("evt_1");
    expect(rows(m.root, "pay-p")).toEqual(["2026-12-15"]);
    expect(rows(m.root, "pay-b")).toEqual(["p_sam"]);
    expect(m.root.querySelector("section[aria-labelledby=pay-b]")!.textContent).toContain("750");
    expect(m.root.querySelectorAll("button, input, select, form")).toHaveLength(0);
    expect(calls.every(c => c.method === "GET")).toBe(true);
  });
});
