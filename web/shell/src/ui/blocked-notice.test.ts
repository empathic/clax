import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import BlockedNotice from "./BlockedNotice.svelte";

const mounted: object[] = [];
afterEach(() => { for (const m of mounted.splice(0)) unmount(m); document.body.replaceChildren(); });
const ID = "7q3k9mzx2b4t", OTHER = "8r4m0nay3c5v";
function show(props: { origins?: string[]; frames?: string[]; admin: boolean; unrestricted?: boolean; permissions?: boolean; review?: boolean; active?: string[]; waiting?: string[] }) {
  const onPermissions = vi.fn(), onReload = vi.fn(), onDismiss = vi.fn(), onReview = vi.fn();
  const target = document.createElement("div");
  document.body.append(target);
  mounted.push(mount(BlockedNotice, { target, props: {
    refused: [...(props.origins ?? []).map(origin => ({ origin, frame: false })), ...(props.frames ?? []).map(origin => ({ origin, frame: true }))],
    view: { admin: props.admin, unrestricted: props.unrestricted ?? false, id: ID, site: `https://${ID}.sites.example`, shell: "https://clax.example", active: props.active ?? [], waiting: props.waiting ?? [] },
    onReview: props.review === false ? null : onReview, onPermissions: props.permissions === false ? null : onPermissions, onReload, onDismiss,
  } }));
  flushSync();
  const buttons = () => [...target.querySelectorAll("button")].map(b => b.textContent);
  return { target, buttons, onReview, onPermissions, onReload, onDismiss };
}

describe("BlockedNotice", () => {
  it("names the sites to an administrator, and its button opens the Permissions panel and changes nothing", () => {
    const n = show({ origins: ["https://cdn.example.com", "wss://relay.example"], admin: true });
    expect(n.target.textContent).toContain("This clax tried to reach 2 other sites, and Clax blocked it.");
    expect(n.target.querySelector("[data-testid=blocked-sites]")!.textContent).toBe("https://cdn.example.com, wss://relay.example");
    expect(n.buttons()).toEqual(["Permissions…", "Dismiss"]);
    n.target.querySelector<HTMLButtonElement>("button")!.click();
    expect(n.onPermissions).toHaveBeenCalledOnce();
    expect(n.onReload).not.toHaveBeenCalled();
  });
  it("gives anyone else one line with no button but Dismiss", () => {
    const n = show({ origins: ["https://cdn.example.com"], admin: false });
    expect(n.target.textContent).toContain("This page tried to load from other sites, and Clax blocked it.");
    expect(n.target.textContent).not.toContain("cdn.example.com");
    expect(n.buttons()).toEqual(["Dismiss"]);
    n.target.querySelector<HTMLButtonElement>("button")!.click();
    expect(n.onDismiss).toHaveBeenCalledOnce();
  });
  it("renders what the page sent as text", () => {
    const n = show({ origins: ["<img src=x onerror=alert(1)>"], admin: true });
    expect(n.target.querySelector("img")).toBeNull();
    expect(n.target.querySelector("[data-testid=blocked-sites]")!.textContent).toBe("<img src=x onerror=alert(1)>");
  });
  it("offers an administrator Reload once the clax is served unrestricted, and anyone else nothing", () => {
    const n = show({ origins: ["https://cdn.example.com"], admin: true, unrestricted: true });
    expect(n.buttons()).toEqual(["Reload", "Dismiss"]);
    n.target.querySelector<HTMLButtonElement>("button")!.click();
    expect(n.onReload).toHaveBeenCalledOnce();
    expect(show({ origins: ["https://cdn.example.com"], admin: false, unrestricted: true }).target.querySelector("[data-blocked-notice]")).toBeNull();
  });
  it("offers no Permissions… where the panel cannot open", () => {
    expect(show({ origins: ["https://cdn.example.com"], admin: true, permissions: false }).buttons()).toEqual(["Dismiss"]);
  });
  it("offers no setting for a framed Clax address or an undeclared clax", () => {
    for (const o of ["https://clax.example", `https://${OTHER}.sites.example`]) expect(show({ frames: [o], admin: true }).buttons(), o).toEqual(["Dismiss"]);
  });
  it("opens the approval of a clax that waits, but adds no second Review beside the approval bar's", () => {
    const n = show({ frames: [`https://${OTHER}.sites.example`], admin: true, waiting: [OTHER] });
    expect(n.buttons()).toEqual(["Review", "Dismiss"]);
    n.target.querySelector<HTMLButtonElement>("button")!.click();
    expect(n.onReview).toHaveBeenCalledOnce();
    expect(show({ frames: [`https://${OTHER}.sites.example`], admin: true, waiting: [OTHER], review: false }).buttons()).toEqual(["Dismiss"]);
  });
  it("offers Reload for a clax approved since", () => {
    const n = show({ frames: [`https://${OTHER}.sites.example`], admin: true, active: [OTHER] });
    expect(n.buttons()).toEqual(["Reload", "Dismiss"]);
    n.target.querySelector<HTMLButtonElement>("button")!.click();
    expect(n.onReload).toHaveBeenCalledOnce();
  });
  it("says a framed clax and other sites on their own lines, each with its button", () => {
    const n = show({ origins: ["https://cdn.example.com"], frames: [`https://${OTHER}.sites.example`], admin: true, waiting: [OTHER] });
    expect([...n.target.querySelectorAll("[data-testid=blocked-sites]")].map(e => e.textContent)).toEqual([OTHER, "https://cdn.example.com"]);
    expect(n.buttons()).toEqual(["Review", "Permissions…", "Dismiss"]);
  });
});
