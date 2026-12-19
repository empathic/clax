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
    refused: [] as unknown[],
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
    // Nothing refused: no section for it.
    expect(m.root.querySelector("section[aria-labelledby=pay-r]")).toBeNull();
  });

  it("says when checkout is off, tripped by the hourly ceiling or paused", async () => {
    const limits = { per_person_hour: 3, per_address_hour: 10, per_hour: 30 };
    stubFetch({ "GET /api/me/bot": meBot({ role: "admin" }), "GET /api/admin/payments": { ...PAYMENTS, checkout: { paused: false, tripped: true, ...limits } } });
    const m = mount(AdminPaymentsPage, {});
    await vi.waitFor(() => expect(m.root.querySelector("section[aria-labelledby=pay-k]")).not.toBeNull());
    const s = m.root.querySelector("section[aria-labelledby=pay-k]")!;
    expect(s.querySelector("h3")!.textContent).toBe("Checkout is off");
    expect(s.textContent).toContain("30 checkouts started within an hour");
  });

  it("lists disputes and early fraud warnings with their charge and deadline", async () => {
    const alerts = [{ provider: "stripe", event_id: "evt_dp1", kind: "charge.dispute.created", charge: "ch_7", payment_intent: "pi_7", order: "ord_7", person: "p_sam", amount_minor: 1000, currency: "usd", reason: "fraudulent", due_by: "2026-12-30T00:00:00Z", at: "2026-12-17" }];
    stubFetch({ "GET /api/me/bot": meBot({ role: "admin" }), "GET /api/admin/payments": { ...PAYMENTS, alerts } });
    const m = mount(AdminPaymentsPage, {});
    await vi.waitFor(() => expect(rows(m.root, "pay-d")).toEqual(["2026-12-17"]));
    const s = m.root.querySelector("section[aria-labelledby=pay-d]")!;
    for (const t of ["Dispute", "ch_7", "fraudulent", "2026-12-30T00:00:00Z", "ord_7"]) expect(s.textContent).toContain(t);
  });

  it("shows no checkout notice while checkout is on", async () => {
    stubFetch({ "GET /api/me/bot": meBot({ role: "admin" }), "GET /api/admin/payments": { ...PAYMENTS, checkout: { paused: false, tripped: false, per_person_hour: 3, per_address_hour: 10, per_hour: 30 } } });
    const m = mount(AdminPaymentsPage, {});
    await vi.waitFor(() => expect(rows(m.root, "pay-o")).toEqual(["2026-12-15"]));
    expect(m.root.querySelector("section[aria-labelledby=pay-k]")).toBeNull();
  });

  it("shows a payment that was paid and not granted, for the owner to settle", async () => {
    const refused = [{ provider: "stripe", event_id: "evt_9", kind: "checkout.session.completed", provider_ref: "cs_test_9", order: "ord_9", code: "order_mismatch", person: "p_sam", credits_milli: 1_000_000, amount_minor: 1, currency: "usd", at: "2026-12-16" }];
    stubFetch({ "GET /api/me/bot": meBot({ role: "admin" }), "GET /api/admin/payments": { ...PAYMENTS, refused } });
    const m = mount(AdminPaymentsPage, {});
    await vi.waitFor(() => expect(rows(m.root, "pay-r")).toEqual(["2026-12-16"]));
    const s = m.root.querySelector("section[aria-labelledby=pay-r]")!;
    expect(s.querySelector("h3")!.textContent).toBe("Paid, not granted");
    for (const t of ["ord_9", "cs_test_9", "evt_9", "p_sam"]) expect(s.textContent).toContain(t);
    expect(m.root.querySelectorAll("button, input, select, form")).toHaveLength(0);
  });
});
