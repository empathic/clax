import { afterEach, describe, expect, it, vi } from "vitest";

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.resetModules(); });

const AID = "7q3k9mzx2b4t";
/** A view whose thread list waits for the owner's approval requests: an open thread sent to an agent. */
const OWNER = { me: { owner: true }, threads: [{ id: "t1", status: "open", sent_to_agent: true }] } as never;

describe("the thread list's wait for this viewer's approval requests", () => {
  it("ends APPROVALS_WAIT_MS after it asked when the inbox does not answer, and the card comes when it does", async () => {
    vi.useFakeTimers();
    let answer: (r: Response) => void = () => {};
    vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(r => { answer = r; })));
    const { APPROVALS_WAIT_MS, approvalKnown } = await import("./thread-approvals");
    const { listReady } = await import("./sidebar-wait");
    const ready = vi.fn();
    void listReady(AID, OWNER).then(ready);
    await vi.advanceTimersByTimeAsync(APPROVALS_WAIT_MS - 1);
    expect(ready).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(ready).toHaveBeenCalledOnce();
    // The list shows without the card; the answer that comes later names it.
    expect(approvalKnown(AID, "t1")).toBeUndefined();
    const item = { id: "i1", approval: { status: "open", thread_id: "t1" } };
    answer(new Response(JSON.stringify({ items: [item] }), { status: 200 }));
    await vi.waitFor(() => expect(approvalKnown(AID, "t1")).toEqual(item));
  });

  it("ends at the answer when it comes first", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ items: [] }), { status: 200 })));
    const { listReady } = await import("./sidebar-wait");
    const ready = vi.fn();
    void listReady(AID, OWNER).then(ready);
    await vi.advanceTimersByTimeAsync(0);
    expect(ready).toHaveBeenCalledOnce();
  });
});
