import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import PublishAnywayDialog from "./PublishAnywayDialog.svelte";
import { offerAnyway } from "./publish-anyway";
import { acceptUndecided, anywayWords, undecidedOf } from "./publish-anyway-offer.svelte";

const HASH1 = `sha256:${"1".repeat(64)}`;

const open: (() => void)[] = [];
afterEach(() => { for (const u of open.splice(0)) u(); document.body.replaceChildren(); });

function show(over: Partial<{ busy: boolean; notice: string | null }> = {}, pack = "<b>board</b>") {
  const calls = { confirm: vi.fn(), cancel: vi.fn() };
  const target = document.createElement("div");
  document.body.append(target);
  const packs = [{ pack, hash: HASH1, path: `/api/artifacts/a1/pack-tests/${HASH1}` }];
  const c = mount(PublishAnywayDialog, { target, props: { packs, busy: false, notice: null, ...over, onConfirm: calls.confirm, onCancel: calls.cancel } });
  open.push(() => unmount(c));
  flushSync();
  const dialog = document.querySelector<HTMLElement>("[data-publish-anyway]")!;
  const button = (name: string) => [...dialog.querySelectorAll("button")].find(b => b.textContent === name)!;
  return { dialog, button, calls };
}

describe("PublishAnywayDialog", () => {
  it("says what publishing anyway means, names each pack as text, and asks to confirm", () => {
    const d = show();
    expect(d.dialog.getAttribute("role")).toBe("alertdialog");
    expect(d.dialog.textContent).toContain("could not be decided on this machine");
    expect(d.dialog.textContent).toContain("The version is then published");
    expect(d.dialog.textContent).toContain("ClaxBot runs leave a pack published this way out until its tests pass");
    expect(d.dialog.textContent).not.toMatch(/approv/i);
    // An author's pack name is text, never markup.
    expect(d.dialog.querySelector("b")).toBeNull();
    expect(d.dialog.querySelector("[data-undecided]")!.textContent).toContain("<b>board</b>");
    // Cancel is focused first; nothing is accepted until confirmed.
    expect(document.activeElement).toBe(d.button("Cancel"));
    expect(d.calls.confirm).not.toHaveBeenCalled();
    d.button("Publish anyway").click();
    expect(d.calls.confirm).toHaveBeenCalledTimes(1);
  });

  it("Escape cancels, and a refusal is shown", () => {
    const d = show({ notice: "Could not publish anyway: decided" });
    expect(d.dialog.querySelector("[role=alert]")!.textContent).toBe("Could not publish anyway: decided");
    d.dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    expect(d.calls.cancel).toHaveBeenCalledTimes(1);
  });
});

describe("the offer's words and write", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("reads the packs to publish anyway from a refusal, only on this daemon's accept route", () => {
    const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
    const e = (accept: unknown) => ({ code: "tests_inconclusive", packs: [{ pack: "board", hash: HASH1, accept }] });
    expect(undecidedOf(e({ method: "PUT", path }))).toEqual([{ pack: "board", hash: HASH1, path }]);
    expect(undecidedOf(e({ method: "PUT", path: "https://elsewhere.example/x" }))).toEqual([]);
    expect(undecidedOf(e({ method: "DELETE", path }))).toEqual([]);
    expect(undecidedOf({ ...e({ method: "PUT", path }), code: "tests_failed" })).toEqual([]);
    expect(undecidedOf(null)).toEqual([]);
    const words = anywayWords([{ pack: "board", hash: HASH1, path }]);
    expect(words).toContain("could not be decided on this machine");
    expect(words).toContain("The version is then published");
    expect(words).toContain("ClaxBot runs leave a pack published this way out until its tests pass on this build");
  });

  it("acceptUndecided puts each accept route with the token", async () => {
    const seen: { url: string; init?: RequestInit }[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      seen.push({ url, init });
      return url === "/api/token" ? new Response(JSON.stringify({ token: "tk" })) : new Response("{}");
    }));
    const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
    await acceptUndecided([{ pack: "board", hash: HASH1, path }]);
    const put = seen.find(c => c.url === path)!;
    expect(put.init?.method).toBe("PUT");
    expect(new Headers(put.init?.headers).get("authorization")).toBe("Bearer tk");
  });
});

describe("offerAnyway", () => {
  afterEach(() => vi.unstubAllGlobals());
  const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
  const refused = { code: "tests_inconclusive", message: "m", packs: [{ pack: "board", hash: HASH1, accept: { method: "PUT", path } }] };

  it("shows nothing for a refusal that names no pack to publish anyway", () => {
    expect(offerAnyway({ code: "tests_failed" }, vi.fn())).toBeNull();
    expect(document.querySelector("[data-publish-anyway]")).toBeNull();
  });

  it("accepts on confirmation, publishes again and closes", async () => {
    const puts: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (init?.method === "PUT") puts.push(url);
      if (url === "/api/token") return new Response(JSON.stringify({ token: "tk" }));
      return new Response("{}");
    }));
    const retry = vi.fn(async () => {});
    const offer = offerAnyway(refused, retry)!;
    flushSync();
    const dialog = document.querySelector<HTMLElement>("[data-publish-anyway]")!;
    expect(dialog.textContent).toContain("could not be decided on this machine");
    [...dialog.querySelectorAll("button")].find(b => b.textContent === "Publish anyway")!.click();
    await vi.waitFor(() => expect(retry).toHaveBeenCalledTimes(1));
    expect(puts).toEqual([path]);
    expect(offer.undecided).toBeNull();
    await vi.waitFor(() => expect(document.querySelector("[data-publish-anyway]")).toBeNull());
  });
});
