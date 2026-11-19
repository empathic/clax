// The tab's title: the page's own name, after the unread count the inbox
// puts before it (`q/badge.ts`). On an artifact's view it is
// "<title> · Clax", as the other pages name themselves ("Tags · Clax",
// "Inbox · Clax"), and "Clax" while no artifact is shown.

/** The unread count before a title, `(N) `. */
export const COUNT = /^\(\d+\) /;

/** Sets `doc`'s title to `base`, keeping the unread count it shows. */
export function setTitle(doc: Document, base: string): void {
  const title = (COUNT.exec(doc.title)?.[0] ?? "") + base;
  if (doc.title !== title) doc.title = title;
}

/** The tab's title for an artifact titled `title` (null: none shown). */
export const tabTitle = (title: string | null): string => (title ? `${title} · Clax` : "Clax");

/** Sets `doc`'s title for an artifact titled `title` (`tabTitle`), keeping
 * the unread count it shows. */
export function setTabTitle(doc: Document, title: string | null): void {
  setTitle(doc, tabTitle(title));
}
