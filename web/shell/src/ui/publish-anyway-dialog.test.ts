import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import { HASH1, packView } from "../test/packs";
import PackApprovalDialog from "./PackApprovalDialog.svelte";
import PublishAnywayDialog from "./PublishAnywayDialog.svelte";
import { offerAnyway } from "./publish-anyway";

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
    expect(d.dialog.textContent).toContain("cannot be approved, and its library runs on nothing, until its tests pass");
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

describe("PackApprovalDialog's tests line", () => {
  it("says the hash's tests on this build, or that it was published anyway and by whom", () => {
    const target = document.createElement("div");
    document.body.append(target);
    const tests = { build: "b", status: "inconclusive" as const, passed: null, total: null, accepted: { by: "owner", accepted_at: "x", via: null } };
    const c = mount(PackApprovalDialog, { target, props: { pack: packView({ tests }), version: 4, title: "Board", busy: false, notice: null, onApprove: vi.fn(), onNotNow: vi.fn(), onClose: vi.fn() } });
    open.push(() => unmount(c));
    flushSync();
    const line = document.querySelector("[data-tests]")!;
    expect(line.getAttribute("data-tests")).toBe("accepted");
    expect(line.textContent).toBe("Its tests could not be decided on this machine; it was published anyway by the owner. It can be approved only once its tests pass; they run again in the background.");
  });
});

describe("offerAnyway", () => {
  afterEach(() => vi.unstubAllGlobals());
  const path = `/api/artifacts/a1/pack-tests/${HASH1}`;
  const refused = { code: "tests_inconclusive", message: "m", packs: [{ pack: "board", hash: HASH1, accept: { method: "PUT", path } }] };

  it("shows nothing for a refusal that names no pack to publish anyway", () => {
    expect(offerAnyway("a1", { code: "tests_failed" }, vi.fn())).toBeNull();
    expect(document.querySelector("[data-publish-anyway]")).toBeNull();
  });

  it("accepts on confirmation, publishes again and closes", async () => {
    const puts: string[] = [];
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (init?.method === "PUT") puts.push(url);
      if (url === "/api/token") return new Response(JSON.stringify({ token: "tk" }));
      return new Response(JSON.stringify({ version: 4, packs: [] }));
    }));
    const retry = vi.fn(async () => {});
    const review = offerAnyway("a1", refused, retry)!;
    flushSync();
    const dialog = document.querySelector<HTMLElement>("[data-publish-anyway]")!;
    expect(dialog.textContent).toContain("could not be decided on this machine");
    [...dialog.querySelectorAll("button")].find(b => b.textContent === "Publish anyway")!.click();
    await vi.waitFor(() => expect(retry).toHaveBeenCalledTimes(1));
    expect(puts).toEqual([path]);
    expect(review.undecided).toBeNull();
    await vi.waitFor(() => expect(document.querySelector("[data-publish-anyway]")).toBeNull());
  });
});
