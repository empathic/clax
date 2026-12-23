// Which of a page's text a comment may carry. A comment's quote, the text
// beside it and its names are read out of the page's DOM, which holds text
// nobody sees and text the page marked private; what a person did not see,
// they cannot decide to send. Anything not known to be shown is left out.
//
// Not caught: text that is laid out but can't be made out (off-screen, tiny,
// clipped, behind something, or in the colour of what is behind it).

import { IGNORE_ATTR, REDACT_ATTR, SHOW_ATTR } from "./anchor";

/** The element around `n` as the page is drawn: through the slot it is shown
 * in, and out of a shadow root to its host. */
const flatParent = (n: Element): Element | null => n.assignedSlot ?? n.parentElement ?? (n.getRootNode() as ShadowRoot).host ?? null;

/** The nearest element at or above `el`, as the page is drawn, that matches `sel`. */
export function closestFlat(el: Element, sel: string): Element | null {
  for (let cur: Element | null = el; cur; cur = flatParent(cur)) if (cur.matches(sel)) return cur;
  return null;
}

/** Whether `el` is in what the page redacts, itself included, or its page is
 * in a frame that is (when this page may read the frame). */
export function inRedacted(el: Element): boolean {
  for (let cur: Element | null | undefined = el; cur; cur = cur.ownerDocument.defaultView?.frameElement) if (closestFlat(cur, `[${REDACT_ATTR}]`)) return true;
  return false;
}

/** Whether `el` is in, or holds, what the page redacts: its attributes and
 * the hash of its HTML would then tell of it. */
export const touchesRedacted = (el: Element) => inRedacted(el) || !!el.querySelector(`[${REDACT_ATTR}]`);

/** Whether its parent does not draw `n`: a child its parent's shadow root
 * gives no slot, or what a closed `<details>` holds. */
function undrawn(n: Element | Text): boolean {
  const p = n.parentElement;
  return !!p && ((!!p.shadowRoot && !n.assignedSlot) || (p.localName === "details" && !p.hasAttribute("open") && n !== p.querySelector(":scope > summary")));
}

/** Elements whose text is typed or chosen, or stands in for what they draw. */
const NOT_ITS_TEXT = /^(textarea|select|canvas|video|audio|object|iframe)$/;

/** Whether `el` alone lets what it holds be sent. */
function open(el: Element): boolean {
  const cs = el.ownerDocument.defaultView?.getComputedStyle(el);
  if (!cs || el.hasAttribute(REDACT_ATTR) || el.hasAttribute(IGNORE_ATTR) || undrawn(el)) return false;
  if (cs.display === "none" || parseFloat(cs.opacity) === 0 || cs.getPropertyValue("content-visibility") === "hidden") return false;
  return !NOT_ITS_TEXT.test(el.localName) || shownTyped(el);
}

/** Whether the page asks for what is typed in `el` to be shown. */
const shownTyped = (el: Element) => !!closestFlat(el, `[${SHOW_ATTR}]`);

/** Whether text in `el` is typed by the reader: it is in an editable region,
 * and not in a part of it that is not editable. */
const editable = (el: Element) => (closestFlat(el, "[contenteditable]")?.getAttribute("contenteditable") ?? "false").toLowerCase() !== "false";

/** A test of whether a comment may carry a text node: only blanks, or shown
 * to the reader, not typed by them (but in `data-clax-show`), and in nothing
 * redacted or ignored. It remembers the elements it has read, so make one
 * for each reading of the page. */
export function sendableText(): (t: Text) => boolean {
  const known = new Map<Element, boolean>();
  const opens = (el: Element): boolean => {
    let ok = known.get(el);
    if (ok === undefined) {
      const up = flatParent(el);
      known.set(el, ok = open(el) && (up ? opens(up) : !inRedacted(el)));
    }
    return ok;
  };
  return t => {
    if (!/\S/.test(t.data)) return true;
    const around = t.assignedSlot ?? t.parentElement;
    // An element may be visible in a hidden one, so only the nearest counts.
    return !!around && !undrawn(t) && opens(around) && (!editable(around) || shownTyped(around)) && !/hidden|collapse/.test(around.ownerDocument.defaultView!.getComputedStyle(around).visibility);
  };
}
