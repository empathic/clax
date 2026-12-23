import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Prompt, PromptAnswer } from "./grants";
import type { CapEnv } from "./host";
import { webauthnHandler } from "./webauthn";

const req = { challenge: "/approve/v1/challenge/i1", assertion: "/approve/v1/assertion/i1" };
const FIRST = "See a request to approve or decline?";
const SECOND = "Approve with your passkey?";
/** Whether the owner's own press in the page came with the call. */
const pressed = { composer: true };
const unpressed = { composer: false };

/** A page's handler whose dialogs the test answers; `asked` is each one shown. */
function page() {
  const asked: { prompt: Prompt; answer(a: PromptAnswer): void }[] = [];
  const env = {
    aid: "7q3k9mzx2b4t", token: "tk", declared: { webauthn: { paths: ["/approve/v1/"] } },
    prompt: (prompt: Prompt) => new Promise<PromptAnswer>(answer => { asked.push({ prompt, answer }); }),
  } as unknown as CapEnv;
  const h = webauthnHandler(env, null as never);
  /** Waits for dialog number `n`, then answers it. */
  const answers = async (n: number, a: PromptAnswer) => {
    await vi.waitFor(() => expect(asked).toHaveLength(n));
    asked[n - 1].answer(a);
  };
  return { h, asked, answers, titles: () => asked.map(a => a.prompt.title) };
}

describe("a page that asks for a passkey without the owner's press", () => {
  let read = 0;
  beforeEach(() => {
    read = 0;
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.startsWith("/approve/v1/challenge/")) {
        read++;
        return new Response(JSON.stringify({ ok: true, publicKey: { challenge: "Y2hhbA" }, intent: { to: "reviewer", text: "Ship it" } }));
      }
      return new Response(JSON.stringify({ artifact: { title: "Fleet" } }));
    }));
    Object.defineProperty(navigator, "credentials", { value: { get: vi.fn() }, configurable: true });
  });
  afterEach(() => { vi.unstubAllGlobals(); });

  for (const refusal of ["deny", "dismiss"] as const) {
    it(`is refused with no dialog after the owner's ${refusal}, until it loads again`, async () => {
      const { h, answers, titles } = page();
      const first = h.call("approve", [req], unpressed);
      await answers(1, refusal);
      await expect(first).rejects.toMatchObject({ code: "cancelled" });
      for (let i = 0; i < 3; i++) await expect(h.call("approve", [req], unpressed)).rejects.toMatchObject({ code: "cancelled" });
      expect(titles()).toEqual([FIRST]);
      expect(read).toBe(0);

      h.reset!();
      const again = h.call("approve", [req], unpressed);
      await answers(2, refusal);
      await expect(again).rejects.toMatchObject({ code: "cancelled" });
      expect(titles()).toEqual([FIRST, FIRST]);
    });
  }

  it("has its waiting calls refused by the same Cancel", async () => {
    const { h, answers, titles } = page();
    const calls = Promise.allSettled([1, 2, 3].map(() => h.call("approve", [req], unpressed)));
    await answers(1, "deny");
    expect((await calls).map(c => c.status)).toEqual(["rejected", "rejected", "rejected"]);
    expect(titles()).toEqual([FIRST]);
    expect(read).toBe(0);
  });

  it("is still asked for the owner's own press after a Cancel", async () => {
    const { h, answers, titles } = page();
    const first = h.call("approve", [req], unpressed);
    await answers(1, "deny");
    await expect(first).rejects.toMatchObject({ code: "cancelled" });
    const own = h.call("approve", [req], pressed);
    await answers(2, "deny");
    await expect(own).rejects.toMatchObject({ code: "cancelled" });
    expect(titles()).toEqual([FIRST, SECOND]);
  });

  it("may ask again after Continue, and a Cancel in the old document does not count in the new one", async () => {
    const { h, answers, titles } = page();
    const first = h.call("approve", [req], unpressed);
    await answers(1, "allow");
    await answers(2, "deny");
    await expect(first).rejects.toMatchObject({ code: "cancelled" });
    const old = h.call("approve", [req], unpressed);
    await vi.waitFor(() => expect(titles()).toEqual([FIRST, SECOND, FIRST]));
    h.reset!();
    await answers(3, "deny");
    await expect(old).rejects.toMatchObject({ code: "cancelled" });
    const next = h.call("approve", [req], unpressed);
    await answers(4, "deny");
    await expect(next).rejects.toMatchObject({ code: "cancelled" });
  });

  it("gets dialogs that take a key's press: a passkey touch comes after both", async () => {
    const { h, asked, answers } = page();
    const call = h.call("approve", [req], unpressed);
    await answers(1, "allow");
    await answers(2, "deny");
    await expect(call).rejects.toMatchObject({ code: "cancelled" });
    expect(asked.map(a => a.prompt.passkeyAfter)).toEqual([true, true]);
  });
});
