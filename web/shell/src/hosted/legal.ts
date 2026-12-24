// A hosted Clax's Terms of Service and Privacy Policy (`me.legal`,
// crates/clax-server/src/hosted.rs). A signed-in person who has not agreed
// to their current version is shown the prompt (LegalPrompt.svelte), once
// per page load, until they agree. The gallery reads `GET /api/hosted/me`
// itself and calls `ask` (its entry calls `askWith` when the bootstrap
// block says so, before the gallery's first paint); the artifact view's
// more menu asks through `hostedMe`, with the block's answer where it has one.
import { mount, unmount } from "svelte";
import * as api from "./api";

let asked: Promise<api.HostedMe | null> | null = null;
let shown = false;

/** The browser's hosted sign-in, asked once per page load, or null on a
 * local daemon (or when asking fails); asks for agreement as `ask` does.
 * `known` is the answer the page already holds (undefined: none), which is
 * not asked for again. */
export function hostedMe(known?: api.HostedMe | null): Promise<api.HostedMe | null> {
  asked ??= (known === undefined ? api.me() : Promise.resolve(known)).then(me => {
    if (me?.legal) ask(me.legal);
    return me;
  }, () => null);
  return asked;
}

/** Shows the prompt when this browser's person has not agreed to `legal`,
 * once per page load; resolves once it is shown or not needed. */
export async function ask(legal: api.HostedLegal): Promise<void> {
  if (legal.agreed !== false || shown) return;
  const m = await import("./LegalPrompt.svelte");
  askWith(legal, m.default);
}

/** `ask` with the prompt's component already loaded: shows it now, in
 * this task (the gallery's entry mounts it with the gallery's first
 * render, from the bootstrap block). */
export function askWith(legal: api.HostedLegal, Prompt: typeof import("./LegalPrompt.svelte").default): void {
  if (legal.agreed !== false || shown) return;
  shown = true;
  const prompt = mount(Prompt, { target: document.body, props: { legal, done: () => void unmount(prompt) } });
}
