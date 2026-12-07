import { afterEach, describe, expect, it } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import OpenInTab from "./open-in-tab.svelte";

const mounted: object[] = [];
afterEach(() => { for (const m of mounted.splice(0)) unmount(m); document.body.replaceChildren(); });
function show(props: { href: string | null; cookiesBlocked?: boolean }) {
  const target = document.createElement("div");
  document.body.append(target);
  mounted.push(mount(OpenInTab, { target, props }));
  flushSync();
  return target;
}

describe("open-in-tab", () => {
  const HREF = "https://a1.clax.run/_clax/v/2/";

  it("says the browser blocks the page's cookies when it blocked them in the frame", () => {
    const t = show({ href: HREF, cookiesBlocked: true });
    expect(t.textContent).toContain("This browser blocks the page's cookies inside Clax, so the page cannot open here.");
    expect(t.querySelector("a")!.getAttribute("href")).toBe(HREF);
    expect(t.querySelector("a")!.textContent).toBe("Open in a tab");
  });

  it("names no cause when the frame's code was refused", () => {
    const t = show({ href: HREF });
    expect(t.textContent).toContain("This browser would not open the page here.");
    expect(t.textContent).not.toContain("cookies");
    expect(t.querySelector("a")!.getAttribute("href")).toBe(HREF);
  });

  it("offers no link when the page opens only on Clax's machine", () => {
    const t = show({ href: null, cookiesBlocked: true });
    expect(t.textContent).toContain("This page opens only on the machine that runs Clax.");
    expect(t.querySelector("a")).toBeNull();
  });
});
