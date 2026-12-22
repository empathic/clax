import { afterEach, describe, expect, it, vi } from "vitest";
import { mount } from "../test/svelte";
import { settle, stubFetch } from "../people/fixtures";
import Landing from "./Landing.svelte";
import SignIn from "./SignIn.svelte";

afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); document.body.replaceChildren(); history.replaceState(null, "", "/"); });

const person = (guest: boolean) => ({ public_id: guest ? "u_mia" : "u_sam", display_name: guest ? "Mia" : "Sam", owner: false, guest });
const ANON = { origin: "https://clax.example", setup_open: false, signed_in: false, member: false, person: null };
const GUEST = { ...ANON, signed_in: true, person: person(true) };
const MEMBER = { ...ANON, signed_in: true, member: true, person: person(false) };

async function landing(answer: object, given: boolean | null = null) {
  const calls = stubFetch({ "GET /api/hosted/me": answer });
  const m = mount(Landing, { member: given });
  await settle();
  return { root: m.root, calls };
}

const button = (root: Element) => root.querySelector<HTMLAnchorElement>("header a.primary");

describe("the landing page's header", () => {
  it("is the shell's header, with no threads; the quickstart's stage is the entry's frame's", async () => {
    const { root } = await landing(ANON);
    expect(root.querySelector("header.gbar h1")?.textContent).toBe("Clax");
    expect(root.querySelector("header.gbar .sub")).toBeNull();
    expect(root.querySelector("iframe")).toBeNull();
    expect(root.querySelector(".threads, .drawer, button.comment")).toBeNull();
  });

  it("offers sign-in to a signed-out visitor", async () => {
    const { root } = await landing(ANON);
    expect(button(root)?.textContent).toBe("Sign in");
    expect(button(root)?.getAttribute("href")).toBe("/signin?next=%2Fstart%2F");
  });

  it("signs in through GitHub back to the landing page", async () => {
    const { root } = await landing(ANON);
    const to = button(root)?.getAttribute("href");
    expect(to).toBe("/signin?next=%2Fstart%2F");

    document.body.replaceChildren();
    history.replaceState(null, "", to);
    stubFetch({ "GET /api/hosted/me": { ...ANON, github: true } });
    const signin = mount(SignIn, {});
    await settle();
    const a = signin.root.querySelector<HTMLAnchorElement>("[data-testid=github-signin]");
    expect(a?.getAttribute("href")).toBe("/auth/github?next=%2Fstart%2F");
  });

  it("offers a member their gallery", async () => {
    const { root } = await landing(MEMBER);
    expect(button(root)?.textContent).toBe("Your gallery");
    expect(button(root)?.getAttribute("href")).toBe("/");
  });

  // A guest's session is signed in, but `/` sends it back here: its button signs in.
  it("offers a guest sign-in, which shows them the sign-in page rather than sending them back", async () => {
    const { root } = await landing(GUEST);
    expect(button(root)?.textContent).toBe("Sign in");
    const to = button(root)!.getAttribute("href")!;
    expect(to).toBe("/signin?next=%2Fstart%2F");

    document.body.replaceChildren();
    history.replaceState(null, "", to);
    stubFetch({ "GET /api/hosted/me": { ...GUEST, github: true } });
    const signin = mount(SignIn, {});
    await settle();
    // Sent on, the page would stay its skeleton; it settles on the guest's card.
    expect(signin.root.textContent).toContain("You are a guest named Mia");
  });

  it("takes the block's word for it, asking nothing", async () => {
    let { root, calls } = await landing(ANON, true);
    expect(button(root)?.textContent).toBe("Your gallery");
    expect(calls).toEqual([]);
    document.body.replaceChildren();
    ({ root, calls } = await landing(MEMBER, false));
    expect(button(root)?.textContent).toBe("Sign in");
    expect(calls).toEqual([]);
  });
});
