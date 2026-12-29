<svelte:options css="injected" />

<script lang="ts" module>
  /** The timeline's rows open into their cards, by thread ID, for the page's life. */
  let expanded: string[] = $state([]);
  const NONE: never[] = [];
</script>

<script lang="ts">
  // The sidebar's two views (spec 2026-11-13, "Two views"): the Timeline |
  // Threads tabs, directly above the list they switch, and the list: the
  // timeline (Timeline.svelte) or the thread list's sections, which the
  // sidebar gives as `sections`. The Threads tab carries a badge with how
  // many threads wait on a person, and says so in its name. At the row's
  // end, in the artifact view, the Pins switch (`view.pins`, an eye and
  // "Pins", pressed while the page's pins show) hides every pin and
  // highlight in the page for the tab's session, and while off says how
  // many pins it hides ("Pins off · 12"). Loaded apart from the
  // sidebar (Sidebar.svelte's `view`), so the extension's side panel, which
  // shows the thread list alone, carries none of this; the timeline is
  // computed here, once, for the tabs and the list.
  import type { Snippet } from "svelte";
  import type { Version } from "../api";
  import type { Thread, Viewer } from "../threads";
  import type { PinsSwitch } from "../view/pins-model";
  import { timeline } from "../view/timeline-model";
  import { type Working, sameNames } from "../view/working-model";
  import { asking } from "./asking.svelte";
  import type { SidebarView } from "./sidebar-view.svelte";
  import Timeline from "./Timeline.svelte";

  type Props = {
    /** The view shown, its switch, the sidebar's outer edge (right by default), and the Pins switch, where the page has pins to hide. */
    view: { now: SidebarView; onChange(v: SidebarView): void; side?: "left" | "right"; pins?: PinsSwitch | null };
    threads: Thread[]; versions: Version[]; working?: Working[]; me?: Viewer | null;
    /** Agents by participant handle (`timeline`'s `names`). */
    names?: ReadonlyMap<string, string>;
    /** The sidebar's clock. */
    now: Date;
    selected: string | null;
    /** The thread marked New, and `onFresh`, which hears the viewer open or close its row. */
    fresh?: string | null; onFresh?(): void;
    /** The pins' numbers; the threads the thread list puts under Detached. */
    numbers: Map<string, number>; detached: Thread[];
    /** What goes above a thread's row, open or not. */
    above?: Snippet<[Thread, Date]>;
    onSeen?(t: Thread): void; onSelect(t: Thread): void;
    /** A thread's card under its row, given the Shift-range order there and the row's close. */
    card: Snippet<[Thread, { order: string[]; close(): void }]>;
    /** The thread list's sections, the empty Open list's hint, and why the
     * cards have no reply box, said above the timeline whenever there is a
     * thread ("" when comments are on or there is none). */
    sections: Snippet; empty: Snippet; note?: string;
  };
  let p: Props = $props();
  const view = $derived(p.view);
  // Each input on its own, so the timeline is computed again only when one
  // of them is a new value, not on every change of the state they come from.
  const threads = $derived(p.threads);
  const versions = $derived(p.versions);
  const working = $derived(p.working ?? NONE);
  const me = $derived(p.me);
  let lastNames: ReadonlyMap<string, string> | undefined;
  const names = $derived((lastNames = sameNames(lastNames, p.names)));
  const asked = $derived(asking.threads);
  const tl = $derived(timeline({ threads, versions, working, me, names, asked }));
  const detached = $derived(new Set(p.detached.map(t => t.id)));
  const VIEWS = ["timeline", "threads"] as const;
  const LABELS = { timeline: "Timeline", threads: "Threads" };
  // On a phone the sidebar is a sheet whose outer edge is its right.
  let phone = $state(false);
  $effect(() => {
    if (typeof matchMedia !== "function") return;
    const m = matchMedia("(max-width: 700px)");
    const on = () => { phone = m.matches; };
    on();
    m.addEventListener("change", on);
    return () => m.removeEventListener("change", on);
  });
  // Arrow keys, Home and End move between the tabs, each choosing the view it names.
  const key = (e: KeyboardEvent, i: number) => {
    const j = e.key === "ArrowRight" ? i + 1 : e.key === "ArrowLeft" ? i - 1 : e.key === "Home" ? 0 : e.key === "End" ? VIEWS.length - 1 : null;
    if (j === null) return;
    e.preventDefault();
    const v = VIEWS[(j + VIEWS.length) % VIEWS.length];
    view.onChange(v);
    document.getElementById(`sb-tab-${v}`)?.focus();
  };
  const needs = $derived(tl.waiting.length ? `${tl.waiting.length} ${tl.waiting.length === 1 ? "needs" : "need"} you` : "");
  const expand = (id: string, o: boolean) => { expanded = [...expanded.filter(x => x !== id), ...(o ? [id] : [])]; };
</script>

<div class="sb-tabs">
  <div role="tablist" aria-label="View">
    {#each VIEWS as v, i (v)}
      <button type="button" role="tab" class="sb-tab" id={`sb-tab-${v}`} aria-selected={view.now === v} aria-controls="sb-panel" tabindex={view.now === v ? 0 : -1}
        aria-label={v === "threads" && needs ? `${LABELS[v]}, ${needs}` : undefined} title={v === "threads" && needs ? needs : undefined}
        onclick={() => view.onChange(v)} onkeydown={e => key(e, i)}>{LABELS[v]}{#if v === "threads" && needs}<span class="sb-badge" aria-hidden="true">{tl.waiting.length}</span>{/if}</button>
    {/each}
  </div>
  {#if view.pins}
    {@const pins = view.pins}
    <button type="button" class="ghost sb-pins" aria-pressed={pins.on} title={`${pins.on ? "Hide" : "Show"} comment pins on the page`} onclick={() => pins.toggle()}
      ><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8s-2.4 4.5-6.5 4.5S1.5 8 1.5 8z" fill="none" stroke="currentColor" stroke-width="1.3"/>{#if pins.on}<circle cx="8" cy="8" r="2" fill="currentColor"/>{:else}<path d="M3 13L13 3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>{/if}</svg
      >Pins{pins.on ? "" : ` off${pins.count ? ` · ${pins.count}` : ""}`}</button>
  {/if}
</div>
<div role="tabpanel" class="sb-panel" id="sb-panel" aria-labelledby={`sb-tab-${view.now}`}>
  {#if view.now === "timeline"}
    {#if p.note}<p class="muted small no-reply">{p.note}</p>{/if}
    <Timeline {tl} threads={p.threads} now={p.now} selected={p.selected} fresh={p.fresh ?? null} onFresh={p.onFresh} numbers={p.numbers} {detached} side={phone ? "right" : view.side ?? "right"}
      {expanded} onExpand={expand} card={p.card} above={p.above} onSeen={p.onSeen} empty={p.empty} />
  {:else}
    {@render p.sections()}
  {/if}
</div>

<style>
  :global {
    .sb-tabs { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 0 16px; border-bottom: 1px solid var(--border); }
    .sb-tabs [role="tablist"] { display: flex; gap: 16px; }
    /* Docked at the bottom the timeline keeps a reading width (`Timeline.svelte`); its tab row keeps the same, so the count at its right stays above the list. */
    @media (min-width: 701px) { [data-drawer="bottom"] .sb-tabs:has(#sb-tab-timeline[aria-selected="true"]) { max-width: 720px; } }
    .sb-tab { min-height: 32px; padding: 6px 0; background: none; border: 0; border-radius: 0; }
    .sb-tab { margin-bottom: -1px; border-bottom: 2px solid transparent; font: 600 14px/1.2 var(--font); color: var(--muted); }
    .sb-tab:not(:disabled):hover { background: none; border-color: transparent; color: var(--fg); }
    .sb-tab[aria-selected="true"], .sb-tab[aria-selected="true"]:not(:disabled):hover { color: var(--fg); border-bottom-color: var(--fg); }
    /* The Pins switch, at the row's end, level with the tabs' words: an eye and its word, quiet; struck through and dashed while the pins are off. */
    .sb-pins { align-self: center; margin-left: auto; gap: 6px; min-height: 28px; padding: 4px 8px; font: 500 12.5px/1.2 var(--font); color: var(--muted); white-space: nowrap; }
    .sb-pins svg { width: 15px; height: 15px; flex: none; }
    .sb-pins:not(:disabled):hover { color: var(--fg); }
    .sb-pins[aria-pressed="false"] { border-style: dashed; border-color: var(--border-strong); }
    .sb-pins[aria-pressed="false"]:not(:disabled):hover { border-color: var(--border-strong); }
    .sb-badge { display: inline-block; min-width: 18px; margin-left: 6px; padding: 0 5px; border-radius: 999px; background: var(--you); color: var(--on-you); font: 700 11px/18px var(--font); text-align: center; vertical-align: 1px; }
    .sb-panel { display: flex; flex-direction: column; gap: 10px; }
    @media (max-width: 700px) { .sb-tab { min-height: 40px; } }
  }
</style>
