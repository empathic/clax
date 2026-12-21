<svelte:options css="injected" />

<script lang="ts" module>
  /** The earlier days unfolded, by local date, for the page's life. */
  let unfolded: string[] = $state([]);
</script>

<script lang="ts">
  // The sidebar's timeline (spec 2026-11-13, "ui/Timeline.svelte"): the
  // artifact's lines newest first under day headings, each thread listed
  // once, as a row under its newest line. A row opens into the thread's
  // card (`card`, the sidebar's own); the selected thread's row opens, and
  // scrolls into view, whenever the selection changes, and the row the
  // previous selection opened closes again unless the viewer took it in hand.
  // The newest day is whole; each earlier one is folded to its summary, with
  // the rows of its threads still pending, and of those open into their
  // cards, beneath it, until it is unfolded or a thread in it is selected.
  // A collapsed row reports its thread looked at as a card does. The band on the list's outer edge shows how many threads are
  // pending at each line, and how many of them wait on a person
  // (band-model.ts): from the top to the first line, the counts now.
  // The list never follows a row that moves: across every update the
  // viewer's place holds (timeline-scroll.ts). At the top of the list new
  // lines appear there; scrolled away from it, what was in view stays put
  // and a "N new" pill at the list's top counts the lines that arrived
  // above, scrolls up to them when pressed, and clears once they are seen.
  import { type Snippet, tick, untrack } from "svelte";
  import { versionAsk } from "./version-ask.svelte";
  import type { Thread } from "../threads";
  import { relativeTime } from "../format";
  import { after } from "../clock";
  import { type Day, type Line, type Timeline, dayKey, daySummary, days, isPending, isWaiting, lineText, rowStatus } from "../view/timeline-model";
  import { type BandRow, band, strokes } from "../view/band-model";
  import { selectable } from "../view/batch-model";
  import { SEEN_AFTER_MS } from "../view/sidebar-model";
  import { plainText } from "../view/md-load.svelte";
  import { type Mark, type Place, freshLines, heldTop } from "../view/timeline-scroll";

  type Props = {
    tl: Timeline; threads: Thread[]; now: Date; selected: string | null;
    /** The thread this viewer just posted: its row says New until opened or
     * closed by hand (`onFresh`), or the mark is let go elsewhere. */
    fresh?: string | null; onFresh?(): void;
    /** The pins' numbers; the threads the thread list puts under Detached. */
    numbers: Map<string, number>; detached: ReadonlySet<string>;
    /** The sidebar's outer edge, where the band is drawn. */
    side: "left" | "right";
    /** The rows open into their cards, and their switch. */
    expanded: readonly string[]; onExpand(id: string, open: boolean): void;
    /** A thread's card under its row, given the Shift-range order (the
     * open, selectable rows, newest line first) and the row's close. */
    card: Snippet<[Thread, { order: string[]; close(): void }]>;
    /** What goes above a thread's row, open or not. */
    above?: Snippet<[Thread, Date]>;
    onSeen?(t: Thread): void;
    /** Follows the lines when there are no threads. */
    empty?: Snippet;
  };
  let p: Props = $props();
  const ds = $derived(days(p.tl.lines, p.now));
  const byId = $derived(new Map(p.threads.map(t => [t.id, t])));
  const whole = (i: number, d: Day) => i === 0 || unfolded.includes(d.date);
  // A folded day's rows: those pending, and those open into their cards.
  const keptIn = (d: Day) => d.lines.flatMap(l => l.here).filter(id => p.expanded.includes(id) || isPending(p.tl.stateOf.get(id) ?? { kind: "resolved" }));
  const waits = (l: Line) => l.here.some(id => isWaiting(p.tl.stateOf.get(id) ?? { kind: "resolved" }));
  let list: HTMLElement | undefined = $state();
  // What is shown, in order, as one flat list: day headings, line heads and
  // thread rows, each keyed by what it stands for. A row is keyed by its
  // thread alone, so when the thread's newest line changes its row, and
  // the card open under it, move rather than being made anew. `end` closes
  // a line's group (its head, or its last row).
  type Item = { key: string; d: Day; i: number } & ({ kind: "day" } | { kind: "line"; l: Line; end: boolean } | { kind: "row"; id: string; end: boolean });
  const entries = $derived(ds.flatMap((d, i): Item[] => [
    { key: `day:${d.date}`, kind: "day", d, i },
    ...(whole(i, d)
      ? d.lines.flatMap((l): Item[] => [
        { key: `line:${l.key}`, kind: "line", d, i, l, end: !l.here.length },
        ...l.here.map((id, k): Item => ({ key: `row:${id}`, kind: "row", d, i, id, end: k === l.here.length - 1 })),
      ])
      : keptIn(d).map((id): Item => ({ key: `row:${id}`, kind: "row", d, i, id, end: false }))),
  ]));
  // The rows shown, in order; the open, selectable ones are a Shift range's order.
  const shown = $derived(entries.flatMap(x => (x.kind === "row" ? [x.id] : [])));
  const order = $derived(shown.filter(id => { const t = byId.get(id); return !!t && p.expanded.includes(id) && selectable(t, false); }));
  // A row that holds focus (its button, what is above it, or its card)
  // keeps it when it moves: moving an element can take focus from it to
  // nowhere, and it is given back, without scrolling to it. `held` is what
  // focus is in inside a row; it is let go once focus has gone elsewhere
  // (to another element, or to nowhere for longer than the move).
  let held: HTMLElement | null = null;
  let heldRow: string | undefined;
  const focusin = (e: FocusEvent) => {
    const box = e.target instanceof HTMLElement ? e.target.closest(".tl-thread") : null;
    held = box ? (e.target as HTMLElement) : null;
    heldRow = box?.querySelector<HTMLElement>(".tl-row")?.dataset.row;
  };
  const focusout = (e: FocusEvent) => {
    const t = e.target;
    if (e.relatedTarget) held = null;
    else queueMicrotask(() => { if (held === t && document.activeElement !== t) held = null; });
  };
  // Each row's day, as last laid out. A row that held focus and is gone (a
  // card closed in a folded day whose row was shown only while open) hands
  // focus to its day's summary.
  let dayOf = new Map<string, string>();
  $effect(() => {
    const nowDay = new Map<string, string>();
    for (const x of entries) if (x.kind === "row") nowDay.set(x.id, x.d.date);
    const wasDay = dayOf;
    dayOf = nowDay;
    const lost = held && !held.isConnected ? heldRow : undefined;
    if (lost && !nowDay.has(lost) && (!document.activeElement || document.activeElement === document.body)) {
      held = null;
      [...(list?.querySelectorAll<HTMLElement>("button.tl-fold") ?? [])].find(b => b.dataset.day === wasDay.get(lost))?.focus();
    }
    const el = held;
    if (el?.isConnected) {
      const a = document.activeElement;
      if (a !== el && (!a || a === document.body)) el.focus({ preventScroll: true });
    }
  });

  // The place held across updates. The scroller is the nearest ancestor
  // that scrolls (the sidebar). Before the DOM changes, where each entry
  // is (`place`); after, the scroller is put back (`heldTop`) and the
  // lines that arrived above while away from the top are counted (`fresh`).
  let sc: HTMLElement | null = null;
  const scroller = (): HTMLElement | null => {
    if (sc?.isConnected && sc.contains(list ?? null)) return sc;
    sc = null;
    for (let e = list?.parentElement; e; e = e.parentElement) {
      const o = getComputedStyle(e).overflowY;
      if (o === "auto" || o === "scroll") return (sc = e);
    }
    return null;
  };
  const keyed = () => [...(list?.children ?? [])].filter((e): e is HTMLElement => e instanceof HTMLElement && !!e.dataset.key);
  // The list's top is in view: the viewer is at the top of the list.
  const topIn = (s: HTMLElement) => !!list && list.getBoundingClientRect().top >= s.getBoundingClientRect().top - 4;
  let place: Place | null = null;
  const capture = (): Place | null => {
    const s = scroller();
    if (!s || !list) return null;
    const edge = s.getBoundingClientRect().top;
    const keys: string[] = [];
    const sight: Mark[] = [];
    for (const e of keyed()) {
      keys.push(e.dataset.key!);
      const r = e.getBoundingClientRect();
      if (r.bottom > edge && sight.length < 24) sight.push({ key: e.dataset.key!, y: r.top - edge });
    }
    return { top: s.scrollTop, atTop: topIn(s), order: keys, marks: sight };
  };
  let seenLines: Map<string, string> | null = null;
  let fresh: string[] = $state([]);
  const look = () => {
    const s = scroller();
    if (!s || !list) return;
    const r = s.getBoundingClientRect();
    const inView = new Set<string>();
    for (const e of list.querySelectorAll<HTMLElement>("[data-band]")) {
      const b = e.getBoundingClientRect();
      if (b.bottom > r.top && b.top < r.bottom) inView.add(e.dataset.band!);
    }
    const out = freshLines(seenLines, p.tl.lines, topIn(s), inView);
    seenLines = out.seen;
    if (out.fresh.join() !== fresh.join()) fresh = out.fresh;
  };
  $effect.pre(() => {
    void entries; void byId; void p.expanded;
    untrack(() => { place = capture(); });
  });
  $effect(() => {
    void entries; void byId; void p.expanded;
    untrack(() => {
      const was = place;
      place = null;
      const s = scroller();
      if (was && s) {
        const edge = s.getBoundingClientRect().top;
        const tops = new Map(keyed().map(e => [e.dataset.key!, e.getBoundingClientRect().top - edge]));
        // The row whose card is being typed in (its reply box, after a post
        // moved it up) stays where it was on screen; a row only opened or
        // read moves up under the "N new" pill, the list holding its place.
        const typing = held?.isConnected && held.matches("textarea, input, [contenteditable]") ? heldRow : undefined;
        const top = heldTop(was, s.scrollTop, tops, typing ? `row:${typing}` : undefined);
        if (Math.abs(top - s.scrollTop) >= 1) s.scrollTop = top;
      }
      look();
    });
  });
  $effect(() => {
    const s = list ? scroller() : null;
    if (!s) return;
    let frame = 0;
    const on = () => { if (!frame) frame = requestAnimationFrame(() => { frame = 0; look(); }); };
    s.addEventListener("scroll", on, { passive: true });
    return () => { s.removeEventListener("scroll", on); cancelAnimationFrame(frame); };
  });
  // The pill: up to the list's newest lines, focus on its first control.
  const toFresh = () => {
    const s = scroller();
    if (!s || !list) return;
    const smooth = typeof matchMedia === "function" && !matchMedia("(prefers-reduced-motion: reduce)").matches;
    list.querySelector<HTMLElement>(".tl-row, .tl-fold")?.focus({ preventScroll: true });
    s.scrollTo({ top: Math.max(0, s.scrollTop + list.getBoundingClientRect().top - s.getBoundingClientRect().top - 8), behavior: smooth ? "smooth" : "auto" });
  };
  // A line's time: relative today, the clock time on an earlier day.
  const today = $derived(dayKey(p.now));
  const when = (d: Day, l: Line) => (d.date === today ? relativeTime(l.at, p.now) : new Date(l.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }));

  // The row the last selection opened, until the viewer opens or closes it
  // by hand. When the selection moves to another thread it closes again,
  // unless its card holds focus or a reply draft.
  let auto: string | null = null;
  const toggle = (id: string, open: boolean) => { if (auto === id) auto = null; if (p.fresh === id) p.onFresh?.(); p.onExpand(id, open); };
  const keeps = (id: string) => {
    const box = [...(list?.querySelectorAll<HTMLElement>(".tl-row") ?? [])].find(r => r.dataset.row === id)?.closest<HTMLElement>(".tl-thread");
    return !!box && (box.contains(document.activeElement) || !!box.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]')?.value.trim());
  };
  const selected = $derived(p.selected);
  $effect(() => {
    const sel = selected;
    if (!sel) return;
    untrack(() => {
      const d = ds.find((x, i) => i > 0 && x.lines.some(l => l.here.includes(sel)));
      if (d && !unfolded.includes(d.date)) unfolded = [...unfolded, d.date];
      if (auto && auto !== sel && p.expanded.includes(auto) && !keeps(auto)) p.onExpand(auto, false);
      // The same thread selected again (after the selection was cleared) keeps its record.
      if (auto !== sel) auto = null;
      if (!p.expanded.includes(sel)) { p.onExpand(sel, true); auto = sel; }
      void tick().then(() => [...(list?.querySelectorAll<HTMLElement>(".tl-row") ?? [])].find(r => r.dataset.row === sel)?.scrollIntoView?.({ block: "nearest" }));
    });
  });

  // A collapsed row is looked at once it has been half visible for
  // SEEN_AFTER_MS. The thread is read by ID when that time is up, so an
  // update of the thread neither restarts the wait nor reports it stale.
  const seen = (id: string) => (el: HTMLElement) => {
    if (!untrack(() => p.onSeen) || typeof IntersectionObserver !== "function") return;
    let cancel = () => {};
    const io = new IntersectionObserver(([e]) => {
      cancel();
      if (e.intersectionRatio >= 0.5) cancel = after(SEEN_AFTER_MS, () => untrack(() => { const t = byId.get(id); if (t) p.onSeen?.(t); }));
    }, { threshold: [0, 0.5] });
    io.observe(el);
    return () => { cancel(); io.disconnect(); };
  };

  // The band: one row per line shown and per folded day (its counts after
  // its newest line), at the vertical centre of its heading as measured,
  // remeasured when what is shown changes or the list changes size.
  const marks = $derived(ds.flatMap((d, i) => (whole(i, d)
    ? d.lines.map(l => ({ key: l.key, pending: l.pending, waiting: l.waiting, v: l.kind === "version" ? l.v : undefined }))
    : [{ key: `day:${d.date}`, pending: d.lines[0].pending, waiting: d.lines[0].waiting, v: undefined }])));
  const shape = $derived(`${marks.map(x => x.key).join()}|${p.expanded.join()}`);
  let ys: Map<string, number> = $state.raw(new Map());
  let height = $state(0);
  const measure = () => {
    if (!list) return;
    const top = list.getBoundingClientRect().top;
    ys = new Map([...list.querySelectorAll<HTMLElement>("[data-band]")].map(e => { const r = e.getBoundingClientRect(); return [e.dataset.band!, r.top - top + r.height / 2]; }));
    height = list.scrollHeight;
  };
  $effect(() => { void shape; untrack(measure); });
  $effect(() => {
    if (!list || typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(measure);
    ro.observe(list);
    return () => ro.disconnect();
  });
  const W = 30;
  const drawn = $derived.by(() => {
    const rows: BandRow[] = marks.flatMap(x => { const y = ys.get(x.key); return y === undefined ? [] : [{ y, pending: x.pending, waiting: x.waiting, v: x.v }]; });
    const present = rows.length ? [{ y: rows[0].y / 2, pending: p.tl.pending.length, waiting: p.tl.waiting.length }] : [];
    return band([...present, ...rows], { top: 0, x0: p.side === "right" ? W : 0, dir: p.side === "right" ? 1 : -1, unit: 4.5 });
  });
  const lines = $derived(strokes(drawn));

  // A thread addressed in a version still listed: its "✓ vN" pill shows that
  // version's line, its day unfolded, scrolled into view and marked (until
  // the next such press).
  let marked: string | null = $state(null);
  const listed = (v: number) => p.tl.lines.some(l => l.key === `version:${v}`);
  function showVersion(v: number) {
    const key = `version:${v}`;
    const d = ds.find(x => x.lines.some(l => l.key === key));
    if (d && ds.indexOf(d) > 0 && !unfolded.includes(d.date)) unfolded = [...unfolded, d.date];
    marked = `line:${key}`;
    void tick().then(() => list?.querySelector<HTMLElement>(`.tl-line[data-key="line:${key}"]`)?.scrollIntoView?.({ block: "center" }));
  }
  // Asked from a pin card: shown once this timeline is here.
  $effect(() => { if (versionAsk.now !== null) untrack(() => { const v = versionAsk.take(); if (v !== null) showVersion(v); }); });
</script>

<!-- The chevron a row or a folded day turns as it opens. -->
{#snippet chev()}<svg class="tl-chev" width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><path d="M4.5 2.5 8 6l-3.5 3.5" /></svg>{/snippet}

<!-- A row's ID is its key's, so it never changes; read untracked, the watch
     on a collapsed row is not restarted when the list around it is recomputed.
     The row reads as the control it is: a chevron, the thread's number as a
     neutral chip, its quote, and its state as a pill (a state, never a verb);
     only the pill carries colour. Open, the row and its card are one box. -->
{#snippet row(key: string, id: string, end: boolean)}
  {@const t = byId.get(id)}
  {#if t}
    {@const st = rowStatus(p.tl.stateOf.get(id) ?? { kind: "resolved" })}
    {@const open = p.expanded.includes(id)}
    {@const n = p.detached.has(id) ? undefined : p.numbers.get(id)}
    {@const sv = p.tl.stateOf.get(id)}
    {@const v = sv?.kind === "addressed" && listed(sv.v) ? sv.v : null}
    <div class={["tl-thread", end && "tl-end", open && "open", p.fresh === id && "fresh"]} data-key={key}>
      {@render p.above?.(t, p.now)}
      <!-- A "✓ vN" pill is its own control, laid over its place in the row (the row is a button: none may hold another). -->
      <div class="tl-rowbox">
      <button type="button" class="tl-row" data-row={id} aria-expanded={open} onclick={() => toggle(id, !open)} {@attach !open && seen(untrack(() => id))}
        >{@render chev()}<span class="tl-n">{#if n !== undefined}<span class="tl-num">{n}</span>{/if}</span><span class="tl-q">{#if p.fresh === id}<span class="fresh-tag">New</span>{/if}{#if p.detached.has(id)}<span class="tl-det">detached</span>{" · "}{/if}{plainText(t.comments[0]?.body ?? "")}</span><span class={["tl-st", st.tone, v !== null && "tl-st-held"]} title={v !== null ? undefined : st.hint}>{st.text}</span></button>
      {#if v !== null}<button type="button" class={["tl-st", st.tone, "tl-vlink"]} title={`Show v${v} in the timeline`} aria-label={`${st.hint}. Show v${v} in the timeline`} onclick={() => showVersion(v)}>{st.text}</button>{/if}
      </div>
      {#if open}{@render p.card(t, { order, close: () => toggle(id, false) })}{/if}
    </div>
  {/if}
{/snippet}

<div class={["timeline", p.side]} bind:this={list} onfocusin={focusin} onfocusout={focusout}>
  <svg class="tl-band" width={W} height={height} aria-hidden="true">
    <path class="tl-band-a" d={drawn.agent} /><path class="tl-band-w" d={drawn.waiting} /><path class="tl-spine" d={lines.spine} /><path class="tl-tick" d={lines.ticks} />
  </svg>
  <!-- Lines that arrived above while the viewer was scrolled away from them. -->
  {#if fresh.length}<div class="tl-new-at"><button type="button" class="tl-new" aria-label={`${fresh.length} new above: show ${fresh.length === 1 ? "it" : "them"}`} onclick={toFresh}>↑ {fresh.length} new</button></div>{/if}
  {#each entries as e (e.key)}
    {@const d = e.d}
    {#if e.kind === "row"}
      {@render row(e.key, e.id, e.end)}
    {:else if e.kind === "line"}
      {@const l = e.l}
      {@const x = lineText(l, p.tl.stateOf)}
      <div class={["tl-line", waits(l) && "wants", e.end && "tl-end", marked === e.key && "marked"]} data-key={e.key}>
        <div class="tl-head" data-band={l.key}><p class="tl-text">{x.text}</p><time class="tl-time" datetime={l.at}>{when(d, l)}</time></div>
        {#if x.sub}<p class="tl-sub">{x.sub}</p>{/if}
      </div>
    {:else if whole(e.i, d)}
      <!-- Days are headed at the level of the thread list's sections (h2). -->
      <h2 class="tl-day" data-key={e.key}>{#if e.i}<button type="button" class="tl-fold" data-day={d.date} aria-expanded="true" onclick={() => (unfolded = unfolded.filter(x => x !== d.date))}>{@render chev()}{d.label}</button>{:else}{d.label}{/if}</h2>
    {:else}
      <h2 class="tl-day" data-key={e.key}><button type="button" class="tl-fold" data-band={`day:${d.date}`} data-day={d.date} aria-expanded="false" onclick={() => (unfolded = [...unfolded, d.date])}>{@render chev()}{daySummary(d, p.now)}</button></h2>
    {/if}
  {/each}
  {#if !p.threads.length}{@render p.empty?.()}{/if}
</div>

<style>
  :global {
    .timeline { position: relative; padding-right: 30px; }
    .timeline.left { padding-right: 0; padding-left: 30px; }
    /* Docked at the bottom the drawer is the window's width: the list keeps a
       reading width, at the drawer's left, so the band stays beside its lines. */
    @media (min-width: 701px) { [data-drawer="bottom"] .timeline { max-width: 720px; } }
    .timeline > .tl-band { position: absolute; top: 0; right: -14px; overflow: visible; pointer-events: none; }
    .timeline.left > .tl-band { right: auto; left: -14px; }
    .tl-band-a { fill: var(--band); } .tl-band-w { fill: var(--you); }
    .tl-spine, .tl-tick { fill: none; stroke-width: 1; } .tl-spine { stroke: var(--border-strong); } .tl-tick { stroke: var(--fg); }
    .tl-day { margin: 16px 0 0; font: 400 12px/1.4 var(--font); color: var(--muted); }
    .timeline > .tl-day:first-of-type { margin-top: 0; }
    /* A folded day is the control it is: a chevron that turns, a surface on hover and press, the focus ring. */
    .tl-fold { min-height: 26px; padding: 3px 8px; margin-left: -8px; gap: 6px; justify-content: flex-start; background: none; border: 1px solid transparent; border-radius: var(--radius-sm);
      font: inherit; color: inherit; white-space: normal; text-align: left; }
    .tl-fold:not(:disabled):hover { background: var(--hover); border-color: transparent; color: var(--fg); }
    .tl-fold:not(:disabled):active { background: var(--border); }
    .tl-chev { flex: none; fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; transition: transform var(--t); }
    [aria-expanded="true"] > .tl-chev { transform: rotate(90deg); }
    .tl-fold > .tl-chev { color: var(--fg); }
    @media (prefers-reduced-motion: reduce) { .tl-chev { transition: none; } }
    /* Lines that arrived above while the viewer was away from them: a pill held at the list's top. */
    .tl-new-at { position: sticky; top: 8px; z-index: 2; height: 0; display: flex; justify-content: center; }
    .tl-new { min-height: 26px; padding: 3px 12px; border-radius: 999px; background: var(--fg); color: var(--bg); border-color: var(--fg); box-shadow: var(--elev-lg); font: 500 12.5px/1.2 var(--font); }
    .tl-new:not(:disabled):hover { background: var(--primary-hover); border-color: var(--primary-hover); }
    /* A line's group: its head, then its rows; the last of them closes it. */
    .tl-line { padding-top: 10px; } .tl-end { padding-bottom: 10px; border-bottom: 1px solid var(--border); }
    .tl-head { display: grid; grid-template-columns: minmax(0, 1fr) auto; column-gap: 12px; align-items: baseline; }
    .tl-text { margin: 0; font-size: 14px; line-height: 1.45; color: var(--muted); overflow-wrap: anywhere; }
    .tl-line.wants .tl-text { color: var(--fg); }
    .tl-time { font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .tl-sub { margin: 2px 0 0; font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
    .tl-thread { margin-top: 4px; }
    /* A row reads as a control: a chevron that turns as it opens, a surface
       on hover and press, the focus ring. The number column is one width for
       every row, so every quote starts at the same x. Open, the row and its
       card are one box. */
    /* The thread this viewer just posted, until they act on it (ThreadCard.svelte draws the same tag on its card). */
    .tl-row .fresh-tag { display: inline-block; margin-right: 6px; padding: 0 6px; border-radius: 999px; background: var(--you); color: var(--on-you); font: 600 10.5px/16px var(--font); vertical-align: 1px; }
    .tl-row { display: grid; grid-template-columns: 12px 24px minmax(0, 1fr) auto; gap: 8px; align-items: center; width: calc(100% + 16px); margin: 0 -8px; min-height: 32px; padding: 4px 8px;
      background: none; border: 1px solid transparent; border-radius: var(--radius-sm); text-align: left; font: 400 13px/1.45 var(--font); color: var(--muted); }
    .tl-row:not(:disabled):hover { background: var(--card); border-color: var(--border-hover); }
    .tl-row:not(:disabled):active { background: var(--hover); }
    .tl-row[aria-expanded="true"], .tl-row[aria-expanded="true"]:not(:disabled):hover { background: var(--card); border-color: var(--border); border-bottom-color: transparent; border-radius: var(--radius-sm) var(--radius-sm) 0 0; }
    .tl-thread.open:has(> .thread-card:hover) > .tl-rowbox > .tl-row { border-color: var(--border-hover); border-bottom-color: transparent; }
    .tl-thread.open:has(> .thread-card.selected) > .tl-rowbox > .tl-row { border-color: var(--border-strong); border-bottom-color: transparent; }
    .tl-row:focus-visible { outline-offset: 0; }
    .tl-row > .tl-chev { color: var(--muted); }
    .tl-row:hover > .tl-chev, .tl-row[aria-expanded="true"] > .tl-chev { color: var(--fg); }
    .tl-row:hover .tl-q, .tl-row[aria-expanded="true"] .tl-q { color: var(--fg); }
    .tl-n { display: flex; justify-content: center; font-size: 12px; font-variant-numeric: tabular-nums; white-space: nowrap; }
    /* The thread's number beside its pill is neutral, an outline: only the pill carries colour. */
    .tl-num { display: inline-grid; place-items: center; box-sizing: border-box; min-width: 20px; height: 20px; padding: 0 4px; border: 1px solid var(--border-strong); border-radius: 999px;
      color: var(--fg); font: 600 11px/1 var(--font); }
    .tl-q { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    /* The state as a pill naming the next move: the viewer's in the notification colour, an agent's in its own, the rest quiet.
       Its words are --muted on --hover at the least: over 4.5:1 in both themes. */
    .tl-st { padding: 0 8px; border-radius: 999px; background: var(--hover); color: var(--muted); font: 500 12px/18px var(--font); font-variant-numeric: tabular-nums; white-space: nowrap; }
    /* The pill's place in the row is kept; the link is laid over it, the row's right padding and border in from its right edge (the row overhangs the box by 8 px). */
    .tl-rowbox { position: relative; }
    .tl-st-held { visibility: hidden; }
    .tl-vlink, .tl-vlink:not(:disabled):hover { position: absolute; right: 1px; top: 50%; transform: translateY(-50%); min-height: 0; border: 0; cursor: pointer; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 40%, transparent); text-underline-offset: 2px; }
    .tl-vlink:not(:disabled):hover { color: var(--fg); text-decoration-color: currentColor; }
    /* A version line a pill showed. */
    .tl-line.marked > .tl-head { background: var(--accent-tint); box-shadow: 0 0 0 4px var(--accent-tint); border-radius: 2px; }
    .tl-st.act { background: var(--comment-hl); color: var(--you-ink); font-weight: 600; }
    .tl-st.agent { background: var(--accent-tint); color: var(--agent-ink); }
    .tl-det { color: var(--muted); }
    .tl-thread > .thread-card { margin: 0 -8px 8px; border-top: 0; border-radius: 0 0 var(--radius-sm) var(--radius-sm); }
    @media (max-width: 700px) { .tl-row, .tl-fold { min-height: 40px; } }
  }
</style>
