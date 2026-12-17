// Whether an agent's question about the shown artifact is open for this
// viewer, as `<html data-questions>` says (set by `q/wire.ts`), for the
// controls that show its dot and name it: the closed sidebar's strip
// (`ShellRail.svelte`) and the more menu's button (`MoreMenu.svelte`). The
// phone's Threads tab draws its dot from the attribute alone
// (`InboxAnchor.svelte`'s styles).
import { createSubscriber } from "svelte/reactivity";

const subscribe = createSubscriber(update => {
  if (typeof MutationObserver !== "function") return;
  const mo = new MutationObserver(update);
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-questions"] });
  return () => mo.disconnect();
});

/** Whether a question about the shown artifact is open; read in an effect or a template, it follows the attribute. */
export const asking = {
  get current(): boolean {
    subscribe();
    return typeof document !== "undefined" && document.documentElement.hasAttribute("data-questions");
  },
};

/** What a control's accessible name adds while a question is open. */
export const ASKING = "a question for you";
