// Whether an agent's question about the shown artifact is open for this
// viewer, as `<html data-questions>` says (set by `q/wire.ts`), for the
// controls that show its dot and name it: the closed sidebar's strip
// (`ShellRail.svelte`) and the more menu's button (`MoreMenu.svelte`). The
// phone's Threads tab draws its dot from the attribute alone
// (`InboxAnchor.svelte`'s styles). The attribute also names the threads the
// questions were asked in, for the timeline.
import { createSubscriber } from "svelte/reactivity";

const subscribe = createSubscriber(update => {
  if (typeof MutationObserver !== "function") return;
  const mo = new MutationObserver(update);
  mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-questions"] });
  return () => mo.disconnect();
});

const read = (): string | null => {
  subscribe();
  return typeof document === "undefined" ? null : document.documentElement.getAttribute("data-questions");
};
let held: { ids: string; set: ReadonlySet<string> } = { ids: "", set: new Set() };

/** `current`: whether a question about the shown artifact is open.
 * `threads`: the open threads such questions were asked in, by ID, the same
 * set until they change (the timeline's `asked`). Read in an effect or a
 * template, each follows the attribute. */
export const asking = {
  get current(): boolean { return read() !== null; },
  get threads(): ReadonlySet<string> {
    const ids = read() ?? "";
    if (ids !== held.ids) held = { ids, set: new Set(ids.split(" ").filter(Boolean)) };
    return held.set;
  },
};

/** What a control's accessible name adds while a question is open. */
export const ASKING = "a question for you";
