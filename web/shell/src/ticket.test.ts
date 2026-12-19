import { describe, expect, it } from "vitest";
import { RENEW_S, TICKET_HEADER, ticketSource, ticketed, withTicket } from "./ticket";

/** A `POST /api/hosted/ticket` that answers each ask with the next of `answers` (the last again once they run out). */
function instance(answers: Array<{ status: number; ticket?: string; expires?: number }>) {
  const asks: RequestInit[] = [];
  const fetchFn = (async (url: RequestInfo | URL, init: RequestInit = {}) => {
    expect(String(url)).toBe("/api/hosted/ticket");
    asks.push(init);
    const { status, ...body } = answers[Math.min(asks.length - 1, answers.length - 1)];
    return new Response(JSON.stringify(status === 200 ? body : { error: { code: "x" } }), { status });
  }) as typeof fetch;
  return { asks, fetchFn };
}

describe("a ticket source", () => {
  it("asks once for callers that ask together, keeps the ticket until RENEW_S before it expires, then asks again", async () => {
    let now = 1_000_000_000_000;
    const { asks, fetchFn } = instance([{ status: 200, ticket: "t1", expires: now / 1000 + 300 }, { status: 200, ticket: "t2", expires: now / 1000 + 600 }]);
    const t = ticketSource(fetchFn, "", () => now);
    expect(t.known()).toBeUndefined();
    expect(await Promise.all([t.get(), t.get()])).toEqual(["t1", "t1"]);
    expect(asks).toHaveLength(1);
    expect(asks[0]).toMatchObject({ method: "POST", credentials: "same-origin", body: "{}" });
    now += (300 - RENEW_S - 1) * 1000;
    expect(await t.get()).toBe("t1");
    expect(t.known()).toBe("t1");
    now += 2000;
    // Within RENEW_S of its end: no longer known, still sent where nothing can wait.
    expect(t.known()).toBeUndefined();
    expect(t.cached()).toBe("t1");
    expect(await t.get()).toBe("t2");
    expect(asks).toHaveLength(2);
  });

  it("asks no more once the route is missing (a local daemon)", async () => {
    const { asks, fetchFn } = instance([{ status: 404 }]);
    const t = ticketSource(fetchFn);
    expect(await t.get()).toBeNull();
    t.forget();
    expect(await t.get()).toBeNull();
    expect(t.known()).toBeNull();
    expect(asks).toHaveLength(1);
  });

  it("without a session (401) asks again only after forget", async () => {
    const { asks, fetchFn } = instance([{ status: 401 }, { status: 200, ticket: "t1", expires: Date.now() / 1000 + 300 }]);
    const t = ticketSource(fetchFn);
    expect(await t.get()).toBeNull();
    expect(await t.get()).toBeNull();
    expect(asks).toHaveLength(1);
    t.forget();
    expect(await t.get()).toBe("t1");
    expect(asks).toHaveLength(2);
  });

  it("goes without a ticket when the request fails, and asks again next time", async () => {
    let calls = 0;
    const t = ticketSource((async () => { calls++; throw new TypeError("Failed to fetch"); }) as typeof fetch);
    expect(await t.get()).toBeNull();
    expect(t.known()).toBeUndefined();
    expect(await t.get()).toBeNull();
    expect(calls).toBe(2);
  });

  it("rides a fetch's header and a WebSocket's address, and nothing without one", () => {
    expect(ticketed({ a: "1" }, "t 1")).toEqual({ a: "1", [TICKET_HEADER]: "t 1" });
    expect(ticketed({ a: "1" }, null)).toEqual({ a: "1" });
    expect(withTicket("wss://h/api/artifacts/x/live", "t 1")).toBe("wss://h/api/artifacts/x/live?ticket=t%201");
    expect(withTicket("wss://h/s?owner_proof=p", "t")).toBe("wss://h/s?owner_proof=p&ticket=t");
    expect(withTicket("wss://h/s", null)).toBe("wss://h/s");
  });
});
