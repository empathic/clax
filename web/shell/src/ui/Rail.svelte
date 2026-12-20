<svelte:options css="injected" />

<script lang="ts">
  // The strip a closed sidebar leaves on the edge it docks to (spec
  // 2026-11-13, "The collapsed form"): the collapsed form of the Activity
  // drawer. Its expand control (a panel icon, `aria-expanded` false) sits in
  // the strip's top corner, where the open drawer's collapse control sits
  // (DrawerChrome.svelte), and names the counts; a press anywhere else on
  // the strip expands the drawer too. With no thread it says "No comments"
  // and draws the versions alone, so there is always something to expand.
  // Top to bottom: how many threads are pending, and how many of them wait
  // on a person; on the outer edge a tally of the pending threads, the
  // waiting ones beyond the agents' as in the band, at most the band's
  // MAX_UNITS marks with the waiting share kept; on the inner edge, level with the tally, a dot in the
  // waiting colour while an agent's question about the artifact is open
  // (`asking`: "needs you" counts threads only, never questions); under the
  // counts, while an agent works (`agent`), its small token with its dot
  // breathing, titled with the whole sentence, a button that opens its card
  // (`onAgent`); then the band (band-model.ts), from the counts now at
  // the top down through the timeline's lines newest first, a fixed step per
  // line and a longer one, with a dotted break and the earlier day's short
  // name, where the day changes; labelled with the versions and the counts.
  // A line below `height` (the plot's, as the caller measures it) is not
  // drawn: the band is clipped, not scrolled. Inside the SVG every part is
  // one path, so no element there is added or removed as the counts change;
  // the labels are positioned over it.
  // Each version drawn owns a stretch of the strip, from its line up to the
  // version above it (the newest, up to the plot's top): hovering it, or
  // focusing its button, opens that version's fly-out beside the strip, with
  // its note, who published it, the threads it addressed and, since it,
  // each thread once, newest first, with what it needs now, and each line of
  // several threads (`segments`, `flyRows`, view/strip-model.ts); nothing in
  // it moves under the pointer: a press on a thread opens the drawer there
  // (`onShow`), a press on a line of several unfolds them in place, and one
  // on the version's stretch itself opens the drawer as it is. While something new waits unseen (`fresh`: a comment posted, a
  // reply or a version, with the drawer collapsed) a dot pulses on the
  // inner edge at the newest line, still for reduced motion.
  // Each count is a button: hovering or focusing it opens a fly-out of its
  // threads ("N pending", "N need you"), each a press away from the drawer
  // there (`onShow`); a press on the count itself expands the drawer on its
  // Threads tab (`onThreads`).
  // Where the page has pins to hide (`pins`, `pinsSwitch`), the strip's foot
  // carries the Pins switch, as the open drawer's tab row does: an eye,
  // pressed while the pins show, struck through and dashed while they are
  // off; the band stops above it, and a press on it never expands the drawer.
  import type { PinsSwitch } from "../view/pins-model";
  import { relativeTime } from "../format";
  import type { Thread } from "../threads";
  import { type BandRow, MAX_UNITS, band, strokes } from "../view/band-model";
  import { type Segment, flyRows, segments } from "../view/strip-model";
  import { type Line, type Timeline, days, lineText, rowStatus } from "../view/timeline-model";

  type Props = {
    tl: Timeline; side: "left" | "right"; working: boolean; asking?: boolean; height: number; onOpen(): void;
    /** The threads the timeline is of, and their pins' numbers, for the fly-outs. */
    threads?: readonly Thread[]; numbers?: Map<string, number>;
    /** The clock the fly-outs' times are read at. */
    now?: Date;
    /** Something new waits unseen. */
    fresh?: boolean;
    /** Opens the drawer on thread `tid`, or as it is (null). */
    onShow?(tid: string | null): void;
    /** The newest working agent: its token's mark and the whole sentence
     * ("@claude working on #4: Rebuilding the chart"). */
    agent?: { mark: string; text: string } | null;
    /** A press on the working agent's token opens its card instead of the drawer. */
    onAgent?(anchor: Element): void;
    /** A press on a count: the drawer expands on its Threads tab. */
    onThreads?(): void;
    /** The Pins switch, where the page has pins to hide (`pinsSwitch`). */
    pins?: PinsSwitch | null;
  };
  let p: Props = $props();

  /** The plot's width (the strip's 56 px less its 1 px border toward the
   * page), one comment's width, where the band starts, where the steps
   * start, a line's step, and the extra step at a day's break. */
  const W = 55, UNIT = 4.5, TOP = 16, FIRST = 14, STEP = 18, BREAK = 20;
  const SHORT = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
  /** The fly-outs' lines of several threads the viewer unfolded, by the line's key: a press unfolds one, never the pointer passing over it. */
  const unfolded: Record<string, boolean> = $state({});
  const pending = $derived(p.tl.pending.length);
  const waiting = $derived(p.tl.waiting.length);
  const needs = (n: number) => (n === 1 ? "needs you" : "need you");
  const label = $derived(`Expand activity: ${p.tl.stateOf.size || pending ? `${pending} pending${waiting ? `, ${waiting} ${needs(waiting)}` : ""}` : "no comments"}${p.asking ? ", a question for you" : ""}`);
  /** Whether the artifact has any thread, open or resolved: without one the strip says "No comments". */
  const any = $derived(p.tl.stateOf.size > 0 || pending > 0);
  const right = $derived(p.side === "right");
  // The edge: the spine's 1 px stroke centred half a pixel in, so all of it is inside the plot.
  const x0 = $derived(right ? W - 0.5 : 0.5);
  const dir = $derived(right ? 1 : -1);
  // The tally: past the cap the waiting marks keep their share, and one shows whenever a thread waits.
  const marks = $derived(Math.min(pending, MAX_UNITS));
  const orange = $derived(!waiting ? 0 : pending <= MAX_UNITS ? waiting : Math.max(1, Math.round((waiting / pending) * marks)));
  // A mark is one comment's width of the band's, measured from the same edge, less a gap.
  const mark = (i: number) => `M${(right ? x0 - (i + 1) * UNIT : x0 + i * UNIT) + 0.75},3 h${UNIT - 1.5} v10 h${1.5 - UNIT} Z`;
  const tally = $derived({
    agents: Array.from({ length: marks - orange }, (_, i) => mark(i)).join(" "),
    waits: Array.from({ length: orange }, (_, i) => mark(marks - orange + i)).join(" "),
  });
  // A day's short name, from its `YYYY-MM-DD`.
  const short = (date: string) => { const [y, m, d] = date.split("-").map(Number); return SHORT[new Date(y, m - 1, d).getDay()]; };
  const plot = $derived.by(() => {
    const rows: BandRow[] = [];
    const placed: { line: Line; y: number }[] = [];
    let y = FIRST;
    // The days' bounds are the lines' own; the clock only names days, which the strip does not.
    fit: for (const [i, d] of days(p.tl.lines, new Date()).entries()) {
      for (const [j, l] of d.lines.entries()) {
        const gap = i > 0 && j === 0;
        y += STEP + (gap ? BREAK : 0);
        if (y > p.height) break fit;
        rows.push({ y, pending: l.pending, waiting: l.waiting, v: l.kind === "version" ? l.v : undefined, gap: gap ? short(d.date) : undefined });
        placed.push({ line: l, y });
      }
    }
    // Above the newest line, the counts now.
    const present = rows.length ? [{ y: (TOP + rows[0].y) / 2, pending, waiting }] : [];
    return { band: band([...present, ...rows], { top: TOP, x0, dir, unit: UNIT, labels: true }), placed };
  });
  const drawn = $derived(plot.band);
  // Each drawn version's stretch: from the stretch above it (the plot's top) to half a step below its line.
  const zones = $derived.by(() => {
    const ys = new Map(plot.placed.map(r => [r.line.key, r.y]));
    let top = 0;
    return segments(plot.placed.map(r => r.line)).map(g => {
      const bottom = ys.get(g.line.key)! + STEP / 2;
      const z = { g, top, height: bottom - top };
      top = bottom;
      return z;
    });
  });
  const byId = $derived(new Map((p.threads ?? []).map(t => [t.id, t])));
  const show = (tid: string | null) => (p.onShow ? p.onShow(tid) : p.onOpen());
  const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;
  const ago = (iso: string) => relativeTime(iso, p.now ?? new Date());
  const lines = $derived(strokes(drawn));
  const gaps = $derived(drawn.gaps.map(g => `M0,${g.y} H${W}`).join(" "));
  const labels = $derived([
    ...drawn.versions.map(v => ({ ...v, kind: "rail-lv" })),
    ...drawn.counts.map(c => ({ ...c, kind: "rail-lc" })),
    ...drawn.gaps.map(g => ({ x: x0 - dir * 30, y: g.y - 7, text: g.text, kind: "rail-lg" })),
  ]);
</script>

<!-- A thread as the fly-outs show it: its number, its first comment, its
     state now (what it needs, as a pill) and, under "Since", when its newest
     line was; a press shows it in the drawer. -->
{#snippet mini(id: string, at?: string)}
  {@const t = byId.get(id)}
  {@const st = p.tl.stateOf.get(id)}
  {#if t}
    <button type="button" class="fly-row" onclick={() => show(id)}>
      <span class="fly-n">{p.numbers?.get(id) ?? "·"}</span><span class="fly-q">{(t.comments[0]?.body ?? "").replace(/\s+/g, " ").trim()}</span>{#if st}{@const r = rowStatus(st)}<span class={["fly-pill", r.act && "fly-act"]} title={r.hint}>{r.text}</span>{/if}{#if at}<span class="fly-when">{ago(at)}</span>{/if}
    </button>
  {/if}
{/snippet}

<!-- A count's fly-out: its threads, in the timeline's order. -->
{#snippet countFly(title: string, ids: readonly string[])}
  <div class="rail-fly" role="group" aria-label={title}>
    <div class="fly-v"><b>{title}</b></div>
    <div class="fly-addr">{#each ids as id (id)}{@render mini(id)}{/each}</div>
    <p class="fly-foot">Click a thread to show it in Activity</p>
  </div>
{/snippet}

{#snippet fly(g: Segment)}
  {@const l = g.line}
  {@const addressed = l.ids.filter(id => byId.has(id))}
  {@const rows = flyRows(g.since, id => byId.has(id))}
  <div class="rail-fly" role="group" aria-label={`Version ${l.v}`}>
    <div class="fly-v"><span class="fly-chip">v{l.v}</span><b>{l.note || (l.v === 1 ? "First version" : `Version ${l.v}`)}</b><span class="fly-when">{ago(l.at)}</span></div>
    <p class="fly-sub">Published by {l.who}{g.current ? " · current" : ""}{addressed.length ? `, addressing ${plural(addressed.length, "comment")}:` : ". It addressed no comments."}</p>
    {#if addressed.length}<div class="fly-addr">{#each addressed as id (id)}{@render mini(id)}{/each}</div>{/if}
    {#if rows.length}
      <h4 class="fly-h">Since v{l.v}</h4>
      <div class="fly-since">
        {#each rows as r (r.key)}
          {#if r.kind === "thread"}
            {@render mini(r.id, r.at)}
          {:else}
            {@const wants = r.ids.some(id => { const st = p.tl.stateOf.get(id); return !!st && rowStatus(st).act; })}
            <div class="fly-line">
              <button type="button" class="fly-head" aria-expanded={!!unfolded[r.key]} onclick={() => { unfolded[r.key] = !unfolded[r.key]; }}>
                <span class={["fly-ic", wants && "fly-act"]} aria-hidden="true">{wants ? "●" : "·"}</span><span class="fly-t">{lineText(r.line, p.tl.stateOf).text}</span><span class="fly-when">{ago(r.at)}<svg class="fly-chev" viewBox="0 0 10 10" aria-hidden="true"><path d="M3.5 2L6.5 5L3.5 8" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg></span>
              </button>
              {#if unfolded[r.key]}<div class="fly-more">{#each r.ids as id (id)}{@render mini(id)}{/each}</div>{/if}
            </div>
          {/if}
        {/each}
      </div>
    {:else}
      <p class="fly-sub">No comments on v{l.v} since.</p>
    {/if}
    <p class="fly-foot">Click a thread to show it in Activity</p>
  </div>
{/snippet}

<div class={["rail", p.side, p.pins && "has-pins"]}>
  <!-- A press anywhere on the strip expands the drawer; the keys reach the same through the expand control. -->
  <button type="button" class="rail-hit" tabindex="-1" aria-hidden="true" onclick={() => p.onOpen()}></button>
  <button type="button" class="rail-toggle" data-shell-control="threads" aria-expanded="false" aria-label={label} title="Expand activity" onclick={() => p.onOpen()}>
    <svg viewBox="0 0 18 18" aria-hidden="true"><rect x="1.5" y="2.5" width="15" height="13" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.4"/><path d="M11.5 2.5v13" stroke="currentColor" stroke-width="1.4"/><path d="M7.5 6.5L5 9l2.5 2.5" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg>
  </button>
  {#if p.pins}
    {@const pins = p.pins}
    <!-- Its name is the drawer's switch's words (SidebarViews.svelte), its title what a press does. -->
    <button type="button" class="rail-pins" aria-pressed={pins.on} aria-label={`Pins${pins.on ? "" : ` off${pins.count ? ` · ${pins.count}` : ""}`}`} title={`${pins.on ? "Hide" : "Show"} pins on the page`} onclick={() => pins.toggle()}
      ><svg viewBox="0 0 16 16" aria-hidden="true"><path d="M1.5 8s2.4-4.5 6.5-4.5S14.5 8 14.5 8s-2.4 4.5-6.5 4.5S1.5 8 1.5 8z" fill="none" stroke="currentColor" stroke-width="1.3"/>{#if pins.on}<circle cx="8" cy="8" r="2" fill="currentColor"/>{:else}<path d="M3 13L13 3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/>{/if}</svg></button>
  {/if}
  {#if any}
    <div class="rail-count">
      <button type="button" class="rail-cb" aria-label={`${pending} pending. Show the threads`} onclick={() => (p.onThreads ? p.onThreads() : p.onOpen())}><span class="rail-n">{pending}</span><span class="rail-cap">pending</span></button>
      {#if pending}{@render countFly(`${pending} pending`, p.tl.pending)}{/if}
    </div>
    <!-- "needs you" is two lines: on one it does not fit the strip with air on both sides. -->
    {#if waiting}
      <div class="rail-count">
        <button type="button" class="rail-cb" aria-label={`${waiting} ${needs(waiting)}. Show the threads`} onclick={() => (p.onThreads ? p.onThreads() : p.onOpen())}><span class="rail-n you">{waiting}</span><span class="rail-cap two">{#each needs(waiting).split(" ") as w, i (i)}{#if i}{" "}{/if}<span>{w}</span>{/each}</span></button>
        {@render countFly(`${waiting} ${needs(waiting)}`, p.tl.waiting)}
      </div>
    {/if}
  {:else}
    <span class="rail-quiet">No comments</span>
  {/if}
  {#if p.agent}<button type="button" class="rail-agent" aria-haspopup="dialog" aria-label={`${p.agent.text}. Show the agent's card`} title={p.agent.text} onclick={e => p.onAgent?.(e.currentTarget)}><span class="tok a sm work" aria-hidden="true">{p.agent.mark}</span></button>{/if}
  <div class="rail-plot">
    <span class="rail-clip" aria-hidden="true">
      <svg width={W} height={p.height}>
        <path class="rail-mark" d={tally.agents} /><path class="rail-mark waits" d={tally.waits} />
        <circle class={["rail-q", p.asking && "on"]} cx={right ? 7 : W - 7} cy="8" r="3.5" />
        <path class="rail-band-a" d={drawn.agent} /><path class="rail-band-w" d={drawn.waiting} /><path class="rail-spine" d={lines.spine} /><path class="rail-tick" d={lines.ticks} /><path class="rail-gap" d={gaps} />
        <circle class={["rail-new", p.fresh && "on"]} cx={right ? 7 : W - 7} cy={plot.placed[0]?.y ?? TOP} r="3.5" />
      </svg>
      <span class={["rail-labels", drawn.anchor]}>
        {#each labels as l (`${l.kind}${l.y}`)}<span class={["rail-l", l.kind]} style:left={`${l.x}px`} style:top={`${l.y}px`}>{l.text}</span>{/each}
      </span>
    </span>
    {#each zones as z (z.g.line.key)}
      <div class={["rail-zone", z.top > 200 && "rail-zone-up"]} style:top={`${z.top}px`} style:height={`${z.height}px`}>
        <button type="button" class="rail-zb" aria-label={`v${z.g.line.v}: ${z.g.line.note || `published by ${z.g.line.who}`}. Expand activity`} onclick={() => show(null)}></button>
        {@render fly(z.g)}
      </div>
    {/each}
  </div>
</div>

<style>
  :global {
    /* The strip lets its fly-outs, and the box beside it (ShellRail.svelte), out over the page. */
    .viewer aside.rail { position: relative; z-index: 5; display: flex; flex-direction: column; min-height: 0; overflow: visible; background: var(--bg); }
    div.rail { position: relative; flex: 1; min-height: 0; width: 100%; display: flex; flex-direction: column; align-items: stretch; justify-content: flex-start; gap: 0;
      padding: 40px 0 0; font: 400 11px/1.2 var(--font); color: var(--fg); white-space: normal; text-align: center; }
    div.rail:hover { background: var(--hover); }
    div.rail > :not(button) { position: relative; pointer-events: none; }
    .rail-hit, .rail-hit:not(:disabled):hover { position: absolute; inset: 0; width: 100%; min-height: 0; padding: 0; background: none; border: 0; border-radius: 0; }
    /* The same control, in the same corner, as the open drawer's collapse (DrawerChrome.svelte's .drawer-toggle): 28 px, 6 px in from the top and the outer edge. */
    .rail-toggle { position: absolute; top: 6px; width: 28px; height: 28px; min-height: 0; padding: 0; display: grid; place-items: center; background: none; border-color: transparent; color: var(--muted); z-index: 1; }
    div.rail.right .rail-toggle { right: 6px; } div.rail.left .rail-toggle { left: 6px; }
    div.rail.left .rail-toggle svg { transform: scaleX(-1); }
    .rail-toggle:not(:disabled):hover { color: var(--fg); background: var(--card); border-color: transparent; }
    .rail-toggle svg { width: 18px; height: 18px; }
    /* Inside the strip, which clips what passes its edge. */
    .rail-toggle:focus-visible { outline-offset: -2px; }
    /* The Pins switch at the strip's foot, 6 px in from the bottom and the outer edge as the expand control is from the top; the plot ends above it. Off, it is struck through, dashed and in the people's tint. */
    div.rail.has-pins { padding-bottom: 40px; }
    .rail-pins { position: absolute; bottom: 6px; width: 28px; height: 28px; min-height: 0; padding: 0; display: grid; place-items: center; background: none; border: 1px solid transparent; color: var(--muted); z-index: 1; }
    div.rail.right .rail-pins { right: 6px; } div.rail.left .rail-pins { left: 6px; }
    .rail-pins svg { width: 16px; height: 16px; }
    .rail-pins:not(:disabled):hover { color: var(--fg); background: var(--card); border-color: var(--border); }
    .rail-pins[aria-pressed="false"], .rail-pins[aria-pressed="false"]:not(:disabled):hover { border-style: dashed; border-color: var(--border-strong); color: var(--you-ink); }
    .rail-pins:focus-visible { outline-offset: -2px; }
    /* "comments" fits the strip's 56 px with a little air on both sides. */
    .rail-quiet { margin: 0 2px 8px; font-size: 10.5px; color: var(--muted); }
    .rail-n { font: 600 22px/1 var(--font); font-variant-numeric: tabular-nums; }
    .rail-n.you { margin-top: 4px; font-size: 15px; color: var(--you-ink); }
    .rail-cap { margin: 2px 0 6px; color: var(--muted); }
    .rail-cap.two > span { display: block; }
    /* A count, a button with its fly-out beside the strip, as a version's stretch has. */
    div.rail > .rail-count { pointer-events: auto; z-index: 3; }
    .rail-cb, .rail-cb:not(:disabled):hover { display: flex; flex-direction: column; align-items: center; width: 100%; min-height: 0; padding: 0; background: none; border: 0; border-radius: 0; color: inherit; font: inherit; }
    .rail-count:hover > .rail-cb, .rail-cb:focus-visible { background: color-mix(in srgb, var(--fg) 7%, transparent); }
    .rail-cb:focus-visible { outline-offset: -2px; }
    .rail-count > .rail-fly { top: -6px; }
    .rail-count:hover > .rail-fly, .rail-count:focus-within > .rail-fly { opacity: 1; visibility: visible; transition: opacity .14s .14s; }
    @media (prefers-reduced-motion: no-preference) { .rail-count:hover > .rail-fly, .rail-count:focus-within > .rail-fly { transform: none; transition: opacity .14s .14s, transform .14s .14s; } }
    .rail-plot { position: relative; flex: 1; min-height: 0; }
    /* Over the versions' stretches, so the working dot's target takes its press; the rest of the drawing takes none (pointer-events from div.rail > :not(button)). */
    .rail-clip { position: absolute; inset: 0; overflow: hidden; z-index: 1; }
    .rail-clip > svg { position: absolute; left: 0; top: 0; overflow: visible; }
    .rail-mark, .rail-band-a { fill: var(--band); } .rail-mark.waits, .rail-band-w { fill: var(--you); }
    .rail-spine, .rail-tick, .rail-gap { fill: none; stroke-width: 1; }
    .rail-spine, .rail-gap { stroke: var(--border-strong); } .rail-tick { stroke: var(--fg); } .rail-gap { stroke-dasharray: 1 3; }
    /* The working agent's small token, centred under the counts, out of the band's way. */
    .rail-agent, .rail-agent:not(:disabled):hover { align-self: center; position: relative; z-index: 1; min-height: 0; margin: 0 0 6px; padding: 2px; border: 0; border-radius: 12px; background: none; }
    .rail-agent:not(:disabled):hover { background: var(--card); }
    .rail-agent:focus-visible { outline-offset: -2px; }
    .rail-q { fill: var(--you); } .rail-q:not(.on) { display: none; }
    .rail-new { fill: var(--you); } .rail-new:not(.on) { display: none; }
    @media (prefers-reduced-motion: no-preference) { .rail-new { animation: rail-new 1.4s ease-in-out infinite; transform-box: fill-box; transform-origin: center; } }
    @keyframes rail-new { 50% { opacity: .35; transform: scale(1.5); } }
    /* A version's stretch, and its fly-out beside the strip, toward the page. */
    .rail-zone { position: absolute; left: 0; width: 100%; pointer-events: auto; }
    .rail-zb, .rail-zb:not(:disabled):hover { position: absolute; inset: 0; width: 100%; min-height: 0; padding: 0; background: none; border: 0; border-radius: 0; }
    .rail-zone:hover > .rail-zb, .rail-zb:focus-visible { background: color-mix(in srgb, var(--fg) 7%, transparent); box-shadow: inset 2px 0 0 var(--fg); }
    div.rail.left .rail-zone:hover > .rail-zb, div.rail.left .rail-zb:focus-visible { box-shadow: inset -2px 0 0 var(--fg); }
    .rail-zb:focus-visible { outline-offset: -2px; }
    .rail-fly { position: absolute; top: -2px; width: 308px; max-height: 420px; overflow: auto; z-index: 2; text-align: left; font: 400 13px/1.4 var(--font); color: var(--fg);
      background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 6px;
      opacity: 0; visibility: hidden; transition: opacity .14s .14s, visibility 0s .3s; }
    div.rail.right .rail-fly { right: calc(100% + 1px); } div.rail.left .rail-fly { left: calc(100% + 1px); }
    .rail-zone-up > .rail-fly { top: auto; bottom: -2px; }
    .rail-zone:hover > .rail-fly, .rail-zone:focus-within > .rail-fly { opacity: 1; visibility: visible; transition: opacity .14s .14s; }
    @media (prefers-reduced-motion: no-preference) { .rail-fly { transform: translateX(6px); transition: opacity .14s .14s, transform .14s .14s, visibility 0s .3s; } div.rail.left .rail-fly { transform: translateX(-6px); }
      .rail-zone:hover > .rail-fly, .rail-zone:focus-within > .rail-fly { transform: none; transition: opacity .14s .14s, transform .14s .14s; } }
    .fly-v { display: flex; align-items: baseline; gap: 6px; padding: 6px 8px 0; } .fly-v b { flex: 1; min-width: 0; font-weight: 600; }
    .fly-chip { font: 600 11px/16px var(--font); padding: 1px 6px; border-radius: 4px; background: var(--accent-tint); color: var(--agent-ink); }
    .fly-sub { margin: 2px 8px 6px; font-size: 12.5px; color: var(--muted); }
    .fly-addr { padding: 0 8px 0 14px; }
    .fly-h { margin: 4px 8px 2px; font: 400 11.5px/1.4 var(--font); color: var(--muted); }
    .fly-line { border-radius: 7px; } .fly-line:hover, .fly-line:focus-within { background: var(--hover); }
    .fly-head, .fly-head:not(:disabled):hover { display: grid; grid-template-columns: 16px minmax(0, 1fr) auto; gap: 6px; align-items: baseline; width: 100%; min-height: 0; padding: 6px 8px;
      background: none; border: 0; border-radius: 7px; text-align: left; font: 400 13px/1.4 var(--font); color: var(--fg); white-space: normal; }
    .fly-ic { text-align: center; color: var(--muted); } .fly-ic.fly-act { color: var(--you-ink); }
    .fly-t, .fly-q { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .fly-when { font-size: 11.5px; color: var(--muted); white-space: nowrap; }
    .fly-more { padding: 0 8px 0 30px; }
    .fly-chev { width: 10px; height: 10px; margin-left: 4px; vertical-align: -1px; } .fly-head[aria-expanded="true"] .fly-chev { transform: rotate(90deg); }
    .fly-row, .fly-row:not(:disabled):hover { display: grid; grid-template-columns: 16px minmax(0, 1fr) auto; grid-auto-columns: auto; grid-auto-flow: column; gap: 6px; align-items: center; width: 100%; min-height: 26px; padding: 3px 6px; margin: 0 0 3px;
      background: none; border: 0; border-radius: 6px; text-align: left; font: 400 12.5px/1.4 var(--font); color: var(--fg); white-space: normal; }
    .fly-row:not(:disabled):hover { background: var(--card); }
    .fly-n { color: var(--muted); text-align: center; font-variant-numeric: tabular-nums; }
    /* Under "Since", a thread's row lines up with a line's: number under the line's mark. */
    .fly-since > .fly-row, .fly-since > .fly-row:not(:disabled):hover { margin: 0; padding: 6px 8px; border-radius: 7px; }
    .fly-since > .fly-row:not(:disabled):hover { background: var(--hover); }
    .fly-pill { font: 500 11.5px/18px var(--font); padding: 0 8px; border-radius: 999px; background: var(--hover); color: var(--muted); white-space: nowrap; }
    .fly-pill.fly-act { background: var(--comment-hl); color: var(--you-ink); font-weight: 600; }
    .fly-foot { margin: 4px 8px; font-size: 11.5px; color: var(--muted); }
    .rail-l { position: absolute; transform: translate(-100%, -50%); font: 10px/1 var(--font); color: var(--muted); font-variant-numeric: tabular-nums; white-space: nowrap; }
    .rail-labels.start .rail-l { transform: translate(0, -50%); }
    .rail-l.rail-lv { color: var(--fg); font-weight: 600; }
  }
</style>
