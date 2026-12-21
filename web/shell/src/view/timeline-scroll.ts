// The expanded timeline's place in its scroller across updates
// (ui/Timeline.svelte). An update (a comment, a reply, a version, a change
// of state) can add lines at the top and move a thread's row up to its
// newer line; the list never follows it. Where the viewer is at the top of
// the list, the new lines simply appear there; scrolled away from it, what
// they were looking at stays where it was on screen, and the lines that
// arrived above are counted for a "N new" pill until they come into view.
// Pure: positions are given, measured by the caller.

/** An entry of the list (a day, a line or a row, by its key) and its top, in px from the scroller's top edge. */
export type Mark = { key: string; y: number };
/** Where the list was before an update: the scroller's `top`
 * (`scrollTop`), whether the list's top was in view, the entries in
 * order, and the marks of those in view or below it, in order. */
export type Place = { top: number; atTop: boolean; order: string[]; marks: Mark[] };

/** The keys in both orders that kept their place relative to each other:
 * a longest run of `before`'s keys that `after` keeps in the same order.
 * The rest moved (a row gone up to a newer line). */
export function stayed(before: readonly string[], after: readonly string[]): Set<string> {
  const at = new Map(after.map((k, i) => [k, i]));
  const both = before.filter(k => at.has(k));
  const pos = both.map(k => at.get(k)!);
  // Longest increasing subsequence of `pos`, by patience sorting.
  const tails: number[] = [];
  const prev: number[] = new Array<number>(pos.length).fill(-1);
  for (let i = 0; i < pos.length; i++) {
    let lo = 0, hi = tails.length;
    while (lo < hi) { const mid = (lo + hi) >> 1; if (pos[tails[mid]] < pos[i]) lo = mid + 1; else hi = mid; }
    if (lo > 0) prev[i] = tails[lo - 1];
    tails[lo] = i;
  }
  const out = new Set<string>();
  for (let i = tails.length ? tails[tails.length - 1] : -1; i >= 0; i = prev[i]) out.add(both[i]);
  return out;
}

/** The scroller's top after an update, given its top `now` and where the
 * entries are now (`after`, px from the scroller's top edge). At the top of
 * the list it stays where it was, so new lines appear above what was read.
 * Away from it, the entry that holds focus (`focused`, by key: a row whose
 * card is being typed in), when it was in view and is still shown, is put
 * back where it was on screen though it moved; else the first mark that is
 * still shown and did not move; with none, the top stays where it was. */
export function heldTop(was: Place, now: number, after: ReadonlyMap<string, number>, focused?: string): number {
  if (was.atTop) return was.top;
  const f = focused === undefined ? undefined : was.marks.find(m => m.key === focused);
  const fy = f && after.get(f.key);
  if (f && fy !== undefined) return Math.max(0, now + (fy - f.y));
  const still = stayed(was.order, [...after.keys()]);
  for (const m of was.marks) {
    const y = after.get(m.key);
    if (y !== undefined && still.has(m.key)) return Math.max(0, now + (y - m.y));
  }
  return was.top;
}

/** A line as the pill counts it: its key and its newest time. A line whose
 * time grows (a comment merged into it) has arrived again. */
export type Seen = ReadonlyMap<string, string>;

/** The lines seen, by key and the time they were seen at, and the lines
 * that arrived since and are not yet seen, newest first. With nothing seen
 * yet (`seen` null: the list just shown) every line is seen. At the top of
 * the list every line is seen; away from it, a line is seen once its head
 * is in view (`inView`, by line key). Lines no longer listed are forgotten. */
export function freshLines(seen: Seen | null, lines: readonly { key: string; at: string }[], atTop: boolean, inView: ReadonlySet<string>): { seen: Map<string, string>; fresh: string[] } {
  const next = new Map<string, string>();
  const fresh: string[] = [];
  for (const l of lines) {
    const was = seen?.get(l.key);
    if (!seen || atTop || was === l.at || inView.has(l.key)) next.set(l.key, l.at);
    else {
      if (was !== undefined) next.set(l.key, was);
      fresh.push(l.key);
    }
  }
  return { seen: next, fresh: fresh.reverse() };
}
