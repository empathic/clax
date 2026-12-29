// The page-wide effects of the inbox: the count in the tab's title and icon,
// and the dot on the threads controls while a question about the shown
// artifact is open. They follow the feeds' listeners (not effects, whose
// root's runtime helper belongs to the shared chunk).
import { setBadge } from "./badge";
import { inThread } from "./model";
import { shared } from "./shared";

/** Keeps the title and icon on the unread count; the result stops it. */
export function followBadge(doc: Document): () => void {
  const { inbox } = shared();
  setBadge(doc, inbox.unread);
  return inbox.onCount(n => setBadge(doc, n));
}

/** Marks `<html data-questions>` while a question about `aid` is open (the
 * closed sidebar's strip, the more menu's button and the phone's Threads
 * tab show a dot: `ui/asking.svelte.ts`, `ui/InboxAnchor.svelte`). Its
 * value is the IDs of the open threads those questions were asked in,
 * space-separated, empty for none. The result stops it. */
export function followDot(doc: Document, aid: string): () => void {
  const { questions } = shared();
  const show = () => {
    const open = questions.byArtifact(aid).filter(q => q.status === "open");
    if (open.length) doc.documentElement.setAttribute("data-questions", [...new Set(open.map(inThread).filter(id => id !== null))].sort().join(" "));
    else doc.documentElement.removeAttribute("data-questions");
  };
  show();
  const off = questions.listen(show);
  return () => { off(); doc.documentElement.removeAttribute("data-questions"); };
}
