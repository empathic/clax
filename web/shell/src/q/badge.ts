// The tab's count of inbox items that wait on the caller (spec
// 2026-10-06-agent-questions-and-inbox §9.7 had it count the unread ones):
// the title takes the prefix `(N) ` and the icon becomes the mark with a
// red-orange dot; at 0 both are as they were.
import { COUNT } from "../view/tab-title";

/** The mark with a red-orange dot, top right, served beside the mark. */
const DOTTED = "/_clax/mark-dot.svg";

/** Shows `n` waiting items in `doc`'s title and icon. */
export function setBadge(doc: Document, n: number): void {
  const base = doc.title.replace(COUNT, "");
  const title = n > 0 ? `(${n}) ${base}` : base;
  if (doc.title !== title) doc.title = title;
  const link = doc.querySelector<HTMLLinkElement>('link[rel~="icon"]');
  if (!link) return;
  // The icon as the page had it, kept on the link while it is swapped.
  const plain = link.dataset.plain ?? link.getAttribute("href") ?? "";
  if (n > 0) {
    link.dataset.plain = plain;
    if (link.getAttribute("href") !== DOTTED) link.setAttribute("href", DOTTED);
  } else if (link.dataset.plain !== undefined) {
    link.setAttribute("href", plain);
    delete link.dataset.plain;
  }
}
