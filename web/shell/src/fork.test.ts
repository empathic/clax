import { afterEach, describe, expect, it, vi } from "vitest";
import { nav } from "./nav";
import { flush, mount } from "./test/svelte";
import ForkDialog from "./ui/ForkDialog.svelte";
import ForkButton from "./ui/ForkButton.svelte";
import MoreMenu from "./ui/MoreMenu.svelte";
import { forkOpen } from "./ui/more-menu.svelte";

const ID = "7q3k9mzx2b4t";
const FORK = "9w2c4hvd7n1p";

/** `fetch` answering the fork route with `answer` (its first call, after
 * `gate` resolves when one is given), recording each fork request. */
function serve(answer: () => Response, gate?: Promise<void>) {
  const sent: unknown[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    if (url === "/api/token") return new Response("{}", { status: 403 });
    if (url === `/api/artifacts/${ID}/fork` && init?.method === "POST") {
      sent.push(JSON.parse(String(init.body)));
      await gate;
      return answer();
    }
    return new Response("{}", { status: 404 });
  }));
  return sent;
}
const made = () => new Response(JSON.stringify({ artifact: { id: FORK, title: "Cyberdeck" }, version: { n: 1 }, url: `/a/${FORK}` }), { status: 201 });

/** `f`'s first truthy value, applying updates before each look. */
const until = <T,>(f: () => T | null | undefined | false): Promise<T> => vi.waitFor(() => {
  flush();
  const v = f();
  if (!v) throw new Error("not reached");
  return v;
});

/** The dialog for v3 of "Cyberdeck", opened from a button that had focus. */
function open() {
  const opener = document.createElement("button");
  document.body.appendChild(opener);
  opener.focus();
  const onClose = vi.fn();
  const m = mount(ForkDialog, { id: ID, n: 3, title: "Cyberdeck", onClose });
  const dialog = document.querySelector<HTMLElement>("[role=dialog]")!;
  const button = (name: string) => [...dialog.querySelectorAll<HTMLButtonElement>("button")].find(b => b.textContent === name)!;
  return { m, opener, onClose, dialog, button };
}

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); document.body.innerHTML = ""; });

describe("the Fork dialog", () => {
  it("asks before forking, says what carries over, and is a labelled modal with focus on Fork", () => {
    const sent = serve(made);
    const { dialog, button } = open();
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(document.getElementById(dialog.getAttribute("aria-labelledby")!)?.textContent).toBe("Fork this version?");
    const body = document.getElementById(dialog.getAttribute("aria-describedby")!)!.textContent!;
    expect(body).toContain("Fork v3 of “Cyberdeck” into an artifact of your own?");
    expect(body).toContain("Comments, saved data and sharing don’t come with it.");
    expect(document.activeElement).toBe(button("Fork"));
    expect(button("Cancel")).toBeTruthy();
    expect(sent).toEqual([]);
  });

  it("Cancel and Escape close it, make no request, and give focus back", async () => {
    const sent = serve(made);
    const a = open();
    flush(() => a.button("Cancel").click());
    expect(a.onClose).toHaveBeenCalledTimes(1);
    a.m.unmount();
    expect(document.activeElement).toBe(a.opener);
    const b = open();
    flush(() => b.dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(b.onClose).toHaveBeenCalledTimes(1);
    await Promise.resolve();
    expect(sent).toEqual([]);
  });

  it("Fork sends one request however often it is pressed, shows that it is forking, then says the fork is made and opens it", async () => {
    let release!: () => void;
    const sent = serve(made, new Promise(r => { release = r; }));
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const { dialog, button, onClose } = open();
    const fork = button("Fork");
    flush(() => fork.click());
    await until(() => sent.length === 1);
    expect(fork.textContent).toBe("Forking…");
    expect(fork.getAttribute("aria-disabled")).toBe("true");
    expect(fork.getAttribute("aria-busy")).toBe("true");
    // A second press, Cancel and Escape while it runs do nothing.
    flush(() => fork.click());
    flush(() => button("Cancel").click());
    flush(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(onClose).not.toHaveBeenCalled();
    release();
    await until(() => assign.mock.calls.length > 0);
    expect(assign.mock.calls).toEqual([[`/a/${FORK}`]]);
    expect(dialog.querySelector("[role=status]")?.textContent).toBe("Forked into “Cyberdeck”. Opening it…");
    expect(fork.textContent).toBe("Opening…");
    flush(() => fork.click());
    expect(sent).toEqual([{ version: 3 }]);
    expect(assign).toHaveBeenCalledTimes(1);
  });

  it("shows a refusal in the dialog, opens nothing, and lets Fork be pressed again", async () => {
    let refuse = true;
    const sent = serve(() => refuse
      ? new Response(JSON.stringify({ error: { code: "too_many_assets", message: "this version names more assets than a fork may copy" } }), { status: 409 })
      : made());
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const { dialog, button } = open();
    flush(() => button("Fork").click());
    const alert = await until(() => dialog.querySelector("[role=alert]"));
    expect(alert.textContent).toBe("The fork was not made: this version names more assets than a fork may copy");
    expect(button("Fork").getAttribute("aria-disabled")).toBe("false");
    expect(assign).not.toHaveBeenCalled();
    refuse = false;
    flush(() => button("Fork").click());
    await until(() => assign.mock.calls.length > 0);
    expect(dialog.querySelector("[role=alert]")).toBeNull();
    expect(sent).toHaveLength(2);
  });
});

describe("the Fork button", () => {
  it("opens the dialog for the shown version, as the more menu's opener does, and sends nothing until Fork", async () => {
    const sent = serve(made);
    const m = mount(ForkButton, { id: ID, shown: 3, title: "Cyberdeck" });
    const button = m.root.querySelector<HTMLButtonElement>("button.fork")!;
    expect(button.getAttribute("aria-haspopup")).toBe("dialog");
    flush(() => button.click());
    const dialog = await until(() => document.querySelector("[role=dialog]"));
    expect(dialog.textContent).toContain("Fork v3 of “Cyberdeck” into an artifact of your own?");
    // A second press while it is open opens no second dialog.
    flush(() => forkOpen.current!());
    await Promise.resolve();
    flush();
    expect(document.querySelectorAll("[role=dialog]")).toHaveLength(1);
    flush(() => dialog.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(document.querySelector("[role=dialog]")).toBeNull();
    // The more menu's opener opens the same dialog.
    flush(() => forkOpen.current!());
    await until(() => document.querySelector("[role=dialog]"));
    expect(sent).toEqual([]);
    m.unmount();
    expect(forkOpen.current).toBeNull();
  });
});

describe("the more menu's Fork item", () => {
  it("at phone width reads Fork… and opens the dialog through onFork", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({ matches: q === "(max-width: 700px)" }));
    const onFork = vi.fn();
    const m = mount(MoreMenu, { rawHref: "/c/x/v/1/", canCopy: true, onCopy: vi.fn(), onVersions: vi.fn(), onFork });
    flush(() => m.root.querySelector<HTMLButtonElement>("button.icon")!.click());
    const item = await until(() => [...m.root.querySelectorAll<HTMLElement>("[role=menuitem]")].find(i => i.textContent === "Fork…"));
    flush(() => item.click());
    expect(onFork).toHaveBeenCalledTimes(1);
    m.unmount();
  });
});
