import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import type { PackEnvironment, PackView } from "../caps/pack-approval";
import { HASH1, HASH2, approval, packView } from "../test/packs";
import PackApprovalDialog from "./PackApprovalDialog.svelte";
import { mount as mountWith } from "../test/svelte";

const open: (() => void)[] = [];
afterEach(() => { for (const u of open.splice(0)) u(); document.body.replaceChildren(); });

function show(pack: PackView = packView(), over: Partial<{ busy: boolean; notice: string | null; environment: PackEnvironment | null }> = {}) {
  const outside = document.createElement("button");
  outside.textContent = "outside";
  document.body.append(outside);
  outside.focus();
  const calls = { approve: vi.fn(), notNow: vi.fn(), close: vi.fn() };
  const target = document.createElement("div");
  document.body.append(target);
  const c = mount(PackApprovalDialog, { target, props: { pack, version: 4, title: "Board", busy: false, notice: null, ...over, onApprove: calls.approve, onNotNow: calls.notNow, onClose: calls.close } });
  open.push(() => unmount(c));
  flushSync();
  const dialog = document.querySelector<HTMLElement>("[role=dialog]")!;
  const button = (name: string) => [...dialog.querySelectorAll("button")].find(b => b.textContent === name)!;
  const box = (op: string) => dialog.querySelector<HTMLInputElement>(`[data-op="${op}"] input`);
  return { outside, dialog, button, box, calls, unmount: () => { unmount(c); open.pop(); flushSync(); } };
}
const key = (el: Element, k: string) => { const e = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }); el.dispatchEvent(e); return e; };

describe("PackApprovalDialog", () => {
  it("names the pack, the version and the exact hash it approves, and what waiting means", () => {
    const d = show();
    expect(d.dialog.querySelector("h2")!.textContent).toBe("Let ClaxBot use the pack “board” on “Board”?");
    expect(d.dialog.querySelector("[data-hash]")!.textContent).toBe(HASH1);
    expect(d.dialog.textContent).toContain("Version 4 carries it");
    expect(d.dialog.querySelector("[data-state]")!.textContent).toBe("Waits for your approval. ClaxBot does not use this pack until you approve it.");
    expect(d.dialog.textContent).toContain("Reads the collections cards and columns");
    expect(d.dialog.textContent).toContain("Writes the collections cards and columns");
    expect(d.dialog.querySelector("#pack-deps")).toBeNull();
  });

  it("names the packs the library calls, each at the hash approving pins", () => {
    const d = show(packView({ depends_on: [{ name: "notes", hash: HASH2, operations: ["list"] }] }));
    const deps = [...d.dialog.querySelectorAll("[data-dep]")].map(l => l.textContent);
    expect(deps).toHaveLength(1);
    expect(deps[0]).toContain("Calls “notes” (list) at sha256:");
    expect(deps[0]).toContain("its calls run only while “notes” is approved at it too");
  });

  it("says each state in plain words", () => {
    for (const [state, words] of [
      ["in_force", "In force: new ClaxBot runs on this clax use it."],
      ["serving", "Approved, not in force: no new run uses it; runs that started on it may still call it until they end."],
      ["withdrawn", "Withdrawn: ClaxBot's calls to it are refused, in runs already started too."],
    ] as const) {
      const d = show(packView({ state }));
      expect(d.dialog.querySelector("[data-state]")!.textContent).toBe(words);
      d.unmount();
    }
  });

  it("ticks the route's default for thread runs, offers the library's writes unticked, and the page's operations no tick", () => {
    const d = show();
    expect(d.box("board.cards")!.checked).toBe(true);
    expect(d.box("board.move")!.checked).toBe(false);
    expect(d.box("board.selection")).toBeNull();
    expect(d.dialog.querySelector("[data-op='board.selection']")!.textContent).toContain("thread runs cannot call it");
    // Approve sends what is ticked when pressed.
    d.box("board.move")!.click();
    d.box("board.cards")!.click();
    flushSync();
    d.button("Approve").click();
    expect(d.calls.approve).toHaveBeenCalledWith(["board.move"]);
    // Approve does not close: the caller closes once the approval lands, or shows the pack anew.
    expect(d.calls.close).not.toHaveBeenCalled();
  });

  it("shows each agent's model, operations and words, and every file in full", () => {
    const long = Array.from({ length: 400 }, (_, i) => `line ${i}`).join("\n");
    const d = show(packView({ texts: { ...packView().texts, "lib.js": long } }));
    const agent = d.dialog.querySelector("[data-agent=groomer]")!;
    expect(agent.textContent).toContain("quick tier; may call board.cards, board.move");
    expect(agent.querySelector("[data-limits]")!.textContent).toBe("no limits of its own: this Clax's apply");
    // What approving means for each: who may start it, as whom, on whose credits.
    expect(d.dialog.querySelector("[data-agents-note]")!.textContent).toBe(
      "Anyone who may send this clax's threads to ClaxBot can start each agent below. It may call the operations shown for it, acting as that person under this clax's document rules and on their credits.",
    );
    expect(d.dialog.querySelector("[data-ticks]")!.textContent).toContain("Runs started from a comment thread may call the ticked ones");
    expect(d.dialog.querySelector("[data-ticks]")!.textContent).toContain("The ticks do not limit the agents below.");
    expect(agent.querySelector("pre")!.textContent).toBe("You groom the board.");
    // Long text is bounded by scrolling, never cut.
    expect(d.dialog.querySelector("[data-file='lib.js']")!.textContent).toBe(long);
    expect([...d.dialog.querySelectorAll("[data-file]")].map(e => e.getAttribute("data-file"))).toEqual(["agents/groomer.json", "agents/groomer.txt", "surface.d.ts", "lib.js", "pack.json"]);
    expect(d.dialog.textContent).toContain("No other hash of this pack was approved before");
  });

  it("shows what changed since the hash approved last as a line diff", () => {
    const before = "export function cards() { return db.list('cards'); }";
    const after = "export function cards() { return db.list('cards'); }\nexport function wipe() { return db.batch([{delete: 'cards'}]); }";
    const d = show(packView({
      hash: HASH2, in_force: HASH1, approvals: [approval({ hash: HASH1 })],
      texts: { ...packView().texts, "lib.js": after, "skills/x.md": "new skill" },
      changes: { since: HASH1, added: ["skills/x.md"], removed: ["agents/old.txt"], changed: [{ path: "lib.js", before, after }] },
    }));
    expect(d.dialog.textContent).toContain(`Since the hash approved on Nov 20, 2026 (sha256:${"1".repeat(12)}).`);
    expect(d.dialog.textContent).toContain("Removed files: agents/old.txt");
    const diff = d.dialog.querySelector("[data-diff='lib.js']")!;
    expect([...diff.querySelectorAll("span")].map(s => `${s.className.split(" ")[0]}|${s.textContent}`)).toEqual([
      `same|  ${before}\n`,
      "add|+ export function wipe() { return db.batch([{delete: 'cards'}]); }\n",
    ]);
    expect(d.dialog.querySelector(".new")!.parentElement!.textContent).toContain("skills/x.md");
  });

  it("renders the author's text as text: no markup, link or image, and hidden characters shown", () => {
    const hostile = '<img src=x onerror="alert(1)"><a href="javascript:alert(2)">click</a><script>alert(3)</script> [docs](https://evil.example) ![i](https://evil.example/i.png) **bold**';
    const d = show(packView({
      name: "board",
      needs: { db: { read: ["<b>cards</b>"] } },
      texts: { "pack.json": "{}", "agents/a.json": '{"model":"<i>quick</i>","allow":["<a href=x>op</a>"],"words":{"file":"a.txt"}}', "agents/a.txt": hostile, "lib.js": "const ok = 1;‮ // reversed" },
    }));
    for (const tag of ["img", "a", "script", "b", "i", "em"]) expect(d.dialog.querySelector(tag)).toBeNull();
    expect(d.dialog.querySelector("[data-agent=a] pre")!.textContent).toBe(hostile);
    expect(d.dialog.textContent).toContain("Reads the collection <b>cards</b>");
    expect(d.dialog.textContent).toContain("<i>quick</i> tier");
    expect(d.dialog.querySelector("[data-file='lib.js']")!.textContent).toBe("const ok = 1;⟨U+202E⟩ // reversed");
  });

  it("approves nothing it cannot show: without the pack's files Approve is off", () => {
    const d = show(packView({ texts: undefined, operations: undefined, needs: undefined, changes: undefined }));
    expect(d.dialog.textContent).toContain("Clax could not read this pack's files here");
    expect(d.button("Approve").disabled).toBe(true);
  });

  it("says why the pack shown is new, and turns Approve off while one is in flight", () => {
    const d = show(packView(), { notice: "This pack changed.", busy: true });
    expect(d.dialog.querySelector("[role=alert]")!.textContent).toBe("This pack changed.");
    expect(d.button("Approve").disabled).toBe(true);
  });

  it("shows each agent's limits, what a run of it may spend, beside its words", () => {
    const d = show(packView({ texts: { ...packView().texts, "agents/groomer.json": '{"kind":"task","allow":["board.cards"],"limits":{"max_steps":6,"max_run_credits":50},"words":{"file":"groomer.txt"}}' } }));
    const agent = d.dialog.querySelector("[data-agent=groomer]")!;
    expect(agent.textContent).toContain("default tier; may call board.cards");
    expect(agent.querySelector("[data-limits]")!.textContent).toBe("at most 6 steps and 50 credits a run");
    expect(agent.querySelector("pre")!.textContent).toBe("You groom the board.");
  });

  it("says beside an agent what this Clax refuses of it: a tier it has no model for, a limit above its own", () => {
    const environment = { tiers: ["quick", "default"], max_steps: 40, max_run_credits: 1000, max_run_minutes: 30 };
    const file = '{"kind":"task","allow":["board.cards"],"model":"huge","limits":{"max_steps":60,"max_run_credits":2500,"max_run_minutes":30},"words":{"file":"groomer.txt"}}';
    const d = show(packView({ texts: { ...packView().texts, "agents/groomer.json": file } }), { environment });
    const agent = d.dialog.querySelector("[data-agent=groomer]")!;
    expect(agent.querySelector("[data-limits]")!.textContent).toBe("at most 60 steps, 2,500 credits and 30 minutes a run");
    expect([...agent.querySelectorAll("[data-refused]")].map(e => e.textContent)).toEqual([
      "This Clax has no tier “huge”: a run of it is refused.",
      "60 steps is above this Clax's 40: a run of it is refused.",
      "2,500 credits is above this Clax's 1,000: a run of it is refused.",
    ]);
    d.unmount();
    // Within this Clax's bounds, or with no bounds known, nothing is said.
    for (const env of [environment, null]) {
      const ok = show(packView(), { environment: env });
      expect(ok.dialog.querySelector("[data-refused]")).toBeNull();
      ok.unmount();
    }
  });

    it("is a modal: opens at its top on its title, the rest inert, Escape closes and gives focus back", () => {
    const d = show();
    expect(document.activeElement).toBe(d.dialog);
    expect(d.dialog.getAttribute("aria-labelledby")).toBe("pack-title");
    expect(d.outside.closest("[inert]")).not.toBeNull();
    key(d.dialog, "Escape");
    expect(d.calls.close).toHaveBeenCalledTimes(1);
    d.unmount();
    expect(d.outside.closest("[inert]")).toBeNull();
    expect(document.activeElement).toBe(d.outside);
  });

  it("Not now closes and hides the bar", () => {
    const d = show();
    d.button("Not now").click();
    expect([d.calls.close.mock.calls.length, d.calls.notNow.mock.calls.length, d.calls.approve.mock.calls.length]).toEqual([1, 1, 0]);
  });

  it("keeps the ticks when the same hash is read again, and starts them anew for a new hash", () => {
    const props = { pack: packView(), version: 4, title: "Board", busy: false, notice: null as string | null, onApprove: vi.fn(), onNotNow: vi.fn(), onClose: vi.fn() };
    const m = mountWith(PackApprovalDialog, props);
    open.push(() => m.unmount());
    const box = (op: string) => m.root.querySelector<HTMLInputElement>(`[data-op="${op}"] input`)!;
    box("board.move").click();
    flushSync();
    m.update({ ...props, pack: packView() });
    expect(box("board.move").checked).toBe(true);
    m.update({ ...props, pack: packView({ hash: HASH2 }), version: 5, notice: "changed" });
    expect(box("board.move").checked).toBe(false);
    expect(box("board.cards").checked).toBe(true);
  });
});
