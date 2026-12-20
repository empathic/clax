<svelte:options css="injected" />

<script lang="ts">
  // The top bar's participants and working summary (spec §8, "Working"): the
  // roster, then two lines saying who works on what, with the elapsed time;
  // its styles carry the sweep under the top bar while anyone works, and the
  // split pins of the threads an agent works on. The block is the button that
  // opens the people panel; it lists everyone present, commenters or not,
  // with their here or away mark, and never where they look. Once more than
  // the viewer is viewing, a count of everyone viewing follows the roster
  // (spectators, beyond the live seats, have no chip). On a live page,
  // an Open page link to the page itself follows it (a page a join merged
  // away links to the page it was merged into instead: its comments go there) (hidden at phone width,
  // where the more menu lists it).
  // Not needed for the first paint: the artifact entry loads it after (`more-menu.svelte.ts`).
  import type { ArtifactController, Loaded, ViewState } from "../view/artifact-controller";
  import { presenceMap, roster, viewingLabel } from "../view/presence-model";
  import { withPeople } from "../view/agent-display";
  import { partFailed } from "../conn-notice";
  import { agentNames, agentShown, summary } from "../view/working-model";
  import Roster from "./Roster.svelte";
  import { botPart } from "./more-menu.svelte";
  import { ticker } from "./ticker.svelte";
  import WorkingSummary from "./WorkingSummary.svelte";

  import type PeoplePanelT from "./PeoplePanel.svelte";
  import type AgentCardT from "./AgentCard.svelte";
  import { resolveAgent } from "../view/agent-card-model";
  import { untrack } from "svelte";
  import { agentCardState, focusPeopleRow, openAgentCard } from "./agent-card.svelte";

  const p: { ctl: ArtifactController; s: ViewState & { data: Loaded }; open: number } = $props();
  // The people panel's code loads on first open (no await block, as the version menu).
  let Panel: typeof PeoplePanelT | null = $state(null);
  // A panel that cannot load says so and closes, so the next press tries again.
  $effect(() => { if (p.s.menu === "people" && !Panel) void import("./PeoplePanel.svelte").then(m => { Panel = m.default; }, () => { partFailed(); p.ctl.closeMenu(); }); });
  // ClaxBot's part loads where it is on for this browser, where the address
  // names a run, or where the artifact's agents list ClaxBot (`builtin`:
  // shown disabled with why, and anyone's runs read-only); each listing of
  // ClaxBot updates what this tab remembers of it.
  // Where the bootstrap block says ClaxBot is on, its part came with the
  // bar's code (`botPart`), so it shows with the bar.
  let lazyBot: typeof import("../bot/ArtifactBot.svelte").default | null = $state(null);
  const Bot = $derived(botPart.current ?? lazyBot);
  let wanted = $state(false);
  const builtin = $derived(p.s.agents.find(a => a.builtin));
  // ClaxBot's part comes when it is known to show: its button and meter take
  // the bar's free end if the bar has shown by then (`topbar-gate.svelte.ts`).
  void (location.hash.startsWith("#run") ? Promise.resolve(true) : import("../bot/me").then(m => m.botOn())).then(on => { if (on) wanted = true; }, () => {});
  $effect(() => {
    const b = builtin;
    if (b) void import("../bot/me").then(m => m.noteListed(b.live, b.unavailable ?? null), () => {});
  });
  $effect(() => { if ((wanted || builtin) && !Bot) void import("../bot/ArtifactBot.svelte").then(m => { lazyBot = m.default; }, () => {}); });
  // The elapsed clock ticks each second while anyone works.
  const tick = ticker(() => p.s.working.length > 0, () => undefined);
  // The agents as last refetched (they join and end as the stream says), the people as loaded.
  const parts = $derived({ people: p.s.data.artifact.participants?.people ?? [], agents: p.s.agents });
  // Agents by name, each with its person when another person's agents are among them.
  const names = $derived(withPeople(agentNames(p.s.working, parts.agents), parts.agents, p.s.me?.public_id));
  const viewing = $derived(viewingLabel(p.s.viewing));
  const busy = $derived(new Set(p.s.working.map(w => w.agent)));
  // An agent's card (AgentCard.svelte), opened from any place that names an
  // agent, loads with the first one; a card that cannot load says so and
  // closes, so the next press tries again.
  let Card: typeof AgentCardT | null = $state(null);
  $effect(() => { if (agentCardState.key && !Card) void import("./AgentCard.svelte").then(m => { Card = m.default; }, () => { partFailed(); agentCardState.key = null; }); });
  // While a card is open, or the people panel is open on an agent's row
  // ("here now ↑"), the roster is lit and that agent's token ringed.
  const ringed = $derived(agentCardState.key ? resolveAgent(agentCardState.key, parts.agents, agentNames(p.s.working, parts.agents), p.s.working) : p.s.menu === "people" ? agentCardState.focus : null);
  // The panel's agent row is forgotten once the panel closes, however it closes.
  $effect(() => { if (p.s.menu !== "people" && untrack(() => agentCardState.focus)) focusPeopleRow(null); });
  let pill: HTMLButtonElement | undefined = $state();
  $effect(() => {
    const h = ringed;
    void parts.agents; void p.s.working;
    for (const t of pill?.querySelectorAll<HTMLElement>(".tok.a") ?? []) t.classList.toggle("ring", !!h && t.dataset.handle === h);
  });
  // A press on an agent's token opens its card; anywhere else on the pill, the people panel.
  function press(e: MouseEvent) {
    const tok = (e.target as Element).closest<HTMLElement>(".tok.a[data-handle]");
    if (tok?.dataset.handle) openAgentCard(tok.dataset.handle, tok);
    else p.ctl.openMenu("people");
  }
  const sum = $derived(summary({
    working: p.s.working, names, mine: new Set(p.s.attention?.open_in ?? []), open: p.open, now: tick.now,
    idle: parts.agents.filter(a => a.live && !busy.has(a.handle)).map(a => agentShown(names.get(a.handle) ?? a.harness, a.harness)), addressed: p.s.decided?.line ?? null, published: p.s.deleted ? null : p.s.newer, rally: p.s.rally, live: !!p.s.data.artifact.live,
  }));
</script>

<button type="button" class="who" class:lit={!!ringed} bind:this={pill} aria-haspopup="dialog" aria-expanded={p.s.menu === "people"} aria-label="People and agents" onclick={press}>
  <Roster people={roster(parts.people, p.s.presence, p.s.spectator ? null : p.s.me ?? null)} agents={parts.agents} working={p.s.working} me={p.s.me?.public_id ?? null} max={p.s.narrow ? 1 : 5} presence={presenceMap(p.s.presence)} />
  {#if viewing}<span class="viewing" title="Everyone viewing, including people beyond the live seats">{viewing}</span>{/if}
  <WorkingSummary s={sum} />
</button>
{#if p.s.data.artifact.live?.merged_into && /^[0-9a-z]{12}$/.test(p.s.data.artifact.live.merged_into)}<a class="open-page merged" href={`/a/${p.s.data.artifact.live.merged_into}`}>Merged into {p.s.data.artifact.live.merged_into_url?.replace(/^\w+:\/\//, "") ?? "another page"}</a>{:else if p.s.data.artifact.live && /^https?:\/\//.test(p.s.data.artifact.live.page_url)}<a class="open-page hide-sm" href={p.s.data.artifact.live.page_url} target="_blank" rel="noopener noreferrer">Open page</a>{/if}
{#if p.s.menu === "people" && Panel}<Panel ctl={p.ctl} s={p.s} onClose={() => p.ctl.closeMenu()} />{/if}
{#if agentCardState.key && Card}<Card ctl={p.ctl} s={p.s} />{/if}
<!-- ClaxBot's button and run panel, and its line in the Send menu (bot/ArtifactBot.svelte), a chunk of its own,
     loaded where ClaxBot is on for this browser, the address names a run (`#run`), or the artifact's agents list it. -->
{#if Bot}<Bot ctl={p.ctl} />{/if}

<style>
  :global {
    .topbar a.open-page { font: 600 14px var(--font); color: var(--accent-ink); padding: 0 6px; white-space: nowrap; }
    button.who { cursor: pointer; font: inherit; color: inherit; text-align: left; }
    /* The pill gives way first (before the title) rather than the top bar overflowing: its summary lines end in an ellipsis. */
    .who { display: flex; align-items: center; gap: 10px; height: 36px; padding: 0 12px 0 5px; border: 1px solid var(--border); border-radius: 999px; background: var(--card); flex: 0 1000 auto; min-width: 0; overflow: hidden; }
    .who > :not(.sum) { flex: none; }
    .who .sum { display: flex; align-items: center; gap: 8px; min-width: 0; }
    .who .sum > [role=status] { display: block; min-width: 0; }
    .who .sum b { display: block; font: 600 13px/1.2 var(--font); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; } .who .sum b.ag { color: var(--agent-ink); }
    .who .viewing { font: 600 11.5px/1 var(--font); color: var(--muted); white-space: nowrap; flex: none; }
    .who .sum small { display: block; font: 400 11.5px/1.3 var(--font); color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .who .sum small.el { flex: none; }
    .thread-pin.onit, .thread-pin.onit:not(:disabled):hover { background: linear-gradient(90deg, var(--pin) 50%, #2f6f2a 50%); color: #fff; text-shadow: 0 0 2px #141413; }
    .topbar.working::after { content: ""; position: absolute; left: 0; bottom: -1px; height: 2px; width: 20%; background: var(--agent); animation: sweep 2.4s cubic-bezier(.4,0,.2,1) infinite; }
    @keyframes sweep { from { transform: translateX(-100%); } to { transform: translateX(400%); } }
    @media (prefers-reduced-motion: reduce) { .topbar.working::after { animation: none; display: none; } }
    /* At phone width the pill shows only while someone works, clipped and giving way before the title does (the title's basis is 80px, theme.css), so the top bar never scrolls sideways; the more menu's People and agents item opens the people panel at any time. */
    @media (max-width: 700px) { .who { height: 36px; padding: 0 5px; gap: 0; flex: 0 1000 auto; overflow: hidden; } .who .sum { display: none; } .who .viewing { padding: 0 5px 0 4px; } .topbar:not(.working) .who { display: none; } }
  }
</style>
