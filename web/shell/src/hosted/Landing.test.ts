import { afterEach, describe, expect, it, vi } from "vitest";
import { mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import { nav } from "../nav";
import Landing from "./Landing.svelte";
import SignIn from "./SignIn.svelte";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

const me = (signed_in: boolean) => ({ origin: "https://clax.example", setup_open: false, signed_in, person: null });

async function landing(signedIn: boolean) {
  stubFetch({ "GET /api/hosted/me": me(signedIn) });
  const m = mount(Landing, {});
  await settle();
  return m.root;
}

describe("the landing page's chrome", () => {
  it("frames the quickstart page under the shell's header, with no threads", async () => {
    const root = await landing(false);
    expect(root.querySelector("header.gbar h1")?.textContent).toBe("Clax");
    expect(root.querySelector("header.gbar .sub")).toBeNull();
    expect(root.querySelector("iframe.lframe")?.getAttribute("src")).toBe("/start/index.html");
    expect(root.querySelector(".threads, .drawer, button.comment")).toBeNull();
  });

  it("offers sign-in to a signed-out visitor", async () => {
    const root = await landing(false);
    expect(root.querySelector("header button.primary")?.textContent).toBe("Sign in");
  });

  it("signs in through GitHub back to the landing page", async () => {
    const assign = vi.spyOn(nav, "assign").mockImplementation(() => {});
    const root = await landing(false);
    root.querySelector<HTMLButtonElement>("header button.primary")?.click();
    expect(assign).toHaveBeenCalledWith("/signin?next=%2Fstart%2F");

    document.body.replaceChildren();
    history.replaceState(null, "", assign.mock.calls[0][0]);
    stubFetch({ "GET /api/hosted/me": { ...me(false), github: true } });
    const signin = mount(SignIn, {});
    await settle();
    const a = signin.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]");
    expect(a?.getAttribute("href")).toBe("/auth/github?next=%2Fstart%2F");
  });

  it("offers a signed-in person their gallery", async () => {
    const root = await landing(true);
    expect(root.querySelector("header button.primary")?.textContent).toBe("Your gallery");
  });
});
