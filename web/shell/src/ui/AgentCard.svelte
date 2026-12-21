<svelte:options css="injected" />

<script lang="ts">
  // An agent's card (`agent-card.svelte.ts`): what it is and what it does,
  // opened from any place the shell names it. Its name, whose agent it is,
  // its harness, whether it is here now (with "here now ↑", which opens the
  // top bar's people panel on its row), what it works on now with the
  // elapsed time, the open threads it owns here, its branch and how long its
  // session has been live; a field the daemon did not send is left out
  // (view/agent-card-model.ts). Every thread it names opens that thread in
  // the drawer. It sits under (or, without room, over) what opened it and
  // follows it as anything scrolls; opened from inside another popover (the
  // people panel, a pin's card) it lies over that one, and closing it goes
  // back to it. Escape or × closes it and gives focus back to its opener;
  // a press outside closes it and leaves focus where the press put it.
  // Loaded with the top bar's people part, on first open.
  import { tick as settled } from "svelte";
  import type { ArtifactController, Loaded, ViewState } from "../view/artifact-controller";
  import { agentCard, resolveAgent } from "../view/agent-card-model";
  import { agentMark } from "../view/agent-display";
  import { agentNames, agentShown } from "../view/working-model";
  import { agentCardState, closeAgentCard, focusPeopleRow } from "./agent-card.svelte";
  import { ticker } from "./ticker.svelte";

  let { ctl, s }: { ctl: ArtifactController; s: ViewState & { data: Loaded } } = $props();
  let box: HTMLDivElement | undefined = $state();
  const tick = ticker(() => s.working.length > 0, () => undefined, 60_000);
  const names = $derived(agentNames(s.working, s.agents));
  const handle = $derived(agentCardState.key ? resolveAgent(agentCardState.key, s.agents, names, s.working) : null);
  const numbers = $derived(ctl.numbers(s));
  const card = $derived(handle ? agentCard({ handle, agents: s.agents, names, working: s.working, threads: s.threads, numbers, me: s.me?.public_id ?? null, now: tick.now }) : null);
  const shown = $derived(card?.name ?? agentCardState.key?.replace(/^@/, "") ?? "");
  const harness = $derived(handle ? s.agents.find(a => a.handle === handle)?.harness ?? s.working.find(w => w.agent === handle)?.harness ?? "" : "");
  // Its name as every other place writes it (`agentShown`: `@name`).
  const label = $derived(agentShown(shown, harness));

  // Placed under its anchor, or over it where the window has no room below;
  // kept inside the window.
  let left = $state(8), top = $state(8);
  function place() {
    const a = agentCardState.anchor;
    if (!box || !a?.isConnected) return;
    const r = a.getBoundingClientRect(), w = box.offsetWidth, h = box.offsetHeight;
    left = Math.max(8, Math.min(r.left, innerWidth - w - 8));
    top = r.bottom + h + 8 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6;
  }
  // Each open (a new agent or anchor) places it and moves focus into it.
  $effect(() => {
    void agentCardState.anchor; void agentCardState.key;
    void settled().then(() => { place(); box?.focus({ preventScroll: true }); });
  });
  // It follows its anchor through any scroll but its own, and a resize.
  $effect(() => {
    const on = (e: Event) => { if (!(e.target instanceof Node && box?.contains(e.target))) place(); };
    addEventListener("scroll", on, true);
    addEventListener("resize", on);
    return () => { removeEventListener("scroll", on, true); removeEventListener("resize", on); };
  });
  // A press outside closes it; one on its anchor is the anchor's, which
  // opens and closes it itself.
  function outside(e: PointerEvent) {
    const t = e.target as Node;
    if (!box || box.contains(t) || agentCardState.anchor?.contains(t)) return;
    closeAgentCard();
  }
  // Escape closes the card before anything under it (the people panel, the
  // controller's menu and comment mode) hears it.
  function escape(e: KeyboardEvent) {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    closeAgentCard(true);
  }
  function openThread(id: string) {
    const t = s.threads.find(x => x.id === id);
    closeAgentCard();
    if (t) ctl.showInDrawer(t);
  }
  // "here now ↑": the people panel, open on this agent's row; the token stays ringed.
  function people() {
    const h = handle;
    closeAgentCard();
    focusPeopleRow(h);
    if (s.menu !== "people") ctl.openMenu("people");
  }
</script>

<svelte:window onpointerdown={outside} onkeydowncapture={escape} />

{#snippet tref(t: { id: string; n: number | null })}<button type="button" class="tref" onclick={() => openThread(t.id)}>{t.n === null ? "a thread" : `#${t.n}`}</button>{/snippet}

<div class="agent-card" role="dialog" aria-label={label} tabindex="-1" bind:this={box} style:left={`${left}px`} style:top={`${top}px`}>
  <header>
    <span class="tok a sm" class:work={!!card?.working} aria-hidden="true">{agentMark(card?.name ?? shown, harness)}</span>
    <h3>{label}</h3>
    <button type="button" class="ghost x" aria-label="Close" onclick={() => closeAgentCard(true)}>×</button>
  </header>
  {#if card}
    <p class="who">{[card.whose, card.harness].filter(Boolean).join(" · ")}{#if card.whose || card.harness}{" · "}{/if}{#if card.here}<button type="button" class="uplink" title={`Show ${label} in People and agents, in the top bar`} onclick={people}>here now ↑</button>{:else}not here{/if}</p>
    {#if card.working}
      <div class="now">
        <b>Working{#if card.working.threads.length}{" on "}{#each card.working.threads as t, i (t.id)}{#if i}{", "}{/if}{@render tref(t)}{/each}{/if}</b>{` · ${card.working.elapsed}`}
        {#if card.working.message}<span class="msg">{card.working.message}</span>{/if}
      </div>
    {:else if card.here}
      <div class="now idle">Idle. It wakes when a thread is sent to it.</div>
    {/if}
    <dl>
      <dt>Holds</dt><dd>{#if card.owned.length}{#each card.owned as t, i (t.id)}{#if i}{", "}{/if}{@render tref(t)}{/each}{:else}no open threads{/if}</dd>
      {#if card.branch}<dt>Branch</dt><dd class="branch">{card.branch}</dd>{/if}
      {#if card.session}<dt>Session</dt><dd>{card.session}</dd>{/if}
    </dl>
  {:else}
    <p class="who">Not on this artifact.</p>
  {/if}
</div>

<style>
  :global {
    .agent-card { position: fixed; z-index: 60; width: 280px; max-width: calc(100vw - 16px); background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 12px; font-size: 13px; color: var(--fg); }
    .agent-card:focus { outline: none; } .agent-card:focus-visible { outline: 2px solid var(--focus, var(--accent)); outline-offset: 2px; }
    .agent-card header { display: flex; align-items: center; gap: 8px; }
    .agent-card h3 { margin: 0; flex: 1; min-width: 0; font: 650 15px/1.2 var(--font); overflow-wrap: anywhere; }
    .agent-card .x { min-height: 0; width: 26px; height: 26px; padding: 0; font-size: 17px; line-height: 1; }
    .agent-card .who { margin: 2px 0 10px; color: var(--muted); font-size: 12.5px; }
    .agent-card .uplink, .agent-card .tref { min-height: 0; padding: 0; border: 0; background: none; color: inherit; font: inherit; text-decoration: underline; text-underline-offset: 2px; cursor: pointer; }
    .agent-card .uplink:not(:disabled):hover, .agent-card .tref:not(:disabled):hover { color: var(--fg); background: none; }
    .agent-card .tref { font-weight: 600; color: var(--fg); }
    .agent-card .now { padding: 7px 9px; border-radius: var(--radius-sm); background: var(--accent-tint); margin-bottom: 10px; line-height: 1.45; }
    .agent-card .now.idle { background: var(--hover); }
    .agent-card .now .msg { display: block; color: var(--muted); overflow-wrap: anywhere; }
    .agent-card dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px 12px; margin: 0; }
    .agent-card dt { color: var(--muted); font-size: 12.5px; } .agent-card dd { margin: 0; overflow-wrap: anywhere; }
    .agent-card dd.branch { font-family: var(--mono, ui-monospace, monospace); font-size: 12px; }
    /* While a card is open, or the people panel is open on an agent's row, the roster is lit and that agent's token ringed. */
    button.who.lit { background: var(--accent-tint); box-shadow: inset 0 0 0 1px var(--agent); }
    button.who .tok.ring { outline: 2px solid var(--fg); outline-offset: 2px; z-index: 1; }
    .people .prow.agent.on { background: var(--accent-tint); }
  }
</style>
