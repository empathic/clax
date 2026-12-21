<svelte:options css="injected" />

<script lang="ts">
  // The top bar's participants and working summary (spec §8, "Working"): the
  // roster, then, while nobody works, two lines saying what is new. While
  // anyone works, the newest working agent's token stands right after the
  // roster as a button of its own, its dot breathing (the bar's one motion,
  // still under reduced motion), with a short label ("on #4"); its name and
  // title say the whole sentence (who, on what, its message, the elapsed
  // time), and a press opens the agent's card. One live region, hidden,
  // says the summary to a screen reader. Its styles carry the split pins of
  // the threads an agent works on too. The roster is the button that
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
  import { agentNames, agentShown, barWork, summary } from "../view/working-model";
  import { agentMark } from "../view/agent-display";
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
    void parts.agents; void p.s.working; void workBtn;
    for (const t of [...pill?.querySelectorAll<HTMLElement>(".tok.a") ?? [], ...workBtn?.querySelectorAll<HTMLElement>(".tok.a") ?? []]) t.classList.toggle("ring", !!h && t.dataset.handle === h);
  });
  // A press on an agent's token opens its card; anywhere else on the pill, the people panel.
  function press(e: MouseEvent) {
    const tok = (e.target as Element).closest<HTMLElement>(".tok.a[data-handle]");
    if (tok?.dataset.handle) openAgentCard(tok.dataset.handle, tok);
    else p.ctl.openMenu("people");
  }
  // Who works on what: the newest working agent's token leaves the roster
  // for a button of its own right after it, its dot breathing, with a
  // short label ("on #4"); its title and name say the whole sentence, and
  // a press opens the agent's card. Other working agents keep their tokens,
  // still, in the roster.
  // While the frame is between documents (no page shown: a session start, a
  // reload) the pins' numbers are those of the page last shown, so the label
  // keeps its "on #2" rather than reading "on 1" until the page is back.
  let shownNumbers = new Map<string, number>();
  const numbers = $derived.by(() => (p.s.file === null ? shownNumbers : (shownNumbers = p.ctl.numbers(p.s))));
  const work = $derived(p.s.working.length ? barWork(p.s.working, names, numbers, tick.now) : null);
  const workAgent = $derived(work ? parts.agents.find(a => a.handle === work.agent) : undefined);
  const workRec = $derived(work ? p.s.working.find(w => w.agent === work.agent) : undefined);
  const workMark = $derived(agentMark(workAgent ? workAgent.name : workRec?.name, workAgent?.harness ?? workRec?.harness ?? ""));
  const more = (n: number) => (n ? ` · ${n} more agent${n === 1 ? "" : "s"} working` : "");
  const workName = $derived(work ? `${work.text}${more(work.others)}. Show ${work.who}'s card` : "");
  const workTitle = $derived(work ? `${work.text} · ${work.elapsed}${more(work.others)}. Show ${work.who}'s card` : "");
  let workBtn: HTMLButtonElement | undefined = $state();
  const sum = $derived(summary({
    working: p.s.working, names, mine: new Set(p.s.attention?.open_in ?? []), open: p.open, now: tick.now,
    idle: parts.agents.filter(a => a.live && !busy.has(a.handle)).map(a => agentShown(names.get(a.handle) ?? a.harness, a.harness)), addressed: p.s.decided?.line ?? null, published: p.s.deleted ? null : p.s.newer, rally: p.s.rally, live: !!p.s.data.artifact.live,
  }));
</script>

<button type="button" class="who" class:lit={!!ringed} bind:this={pill} aria-haspopup="dialog" aria-expanded={p.s.menu === "people"} aria-label="People and agents" onclick={press}>
  <Roster people={roster(parts.people, p.s.presence, p.s.spectator ? null : p.s.me ?? null)} agents={work ? parts.agents.filter(a => a.handle !== work.agent) : parts.agents} working={p.s.working} me={p.s.me?.public_id ?? null} max={p.s.narrow ? 1 : 5} presence={presenceMap(p.s.presence)} />
  {#if viewing}<span class="viewing" title="Everyone viewing, including people beyond the live seats">{viewing}</span>{/if}
  {#if !work}<WorkingSummary s={sum} />{/if}
</button>
{#if work}
  <button type="button" class="who-work" bind:this={workBtn} aria-haspopup="dialog" aria-label={workName} title={workTitle} onclick={e => openAgentCard(work.agent, e.currentTarget)}
    ><span class="tok a work" data-handle={work.agent} aria-hidden="true">{workMark}</span>{#if work.label}<span class="wlab" aria-hidden="true">{work.label}</span>{/if}</button>
{/if}
<!-- What the summary says, for a screen reader, in one live region that stays whatever the bar shows. -->
<span class="who-live" role="status" aria-live="polite" aria-atomic="true">{work ? work.text : sum.line1}, {sum.line2}</span>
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
    .who .sum > .lines { display: block; min-width: 0; }
    .who .sum b { display: block; font: 600 13px/1.2 var(--font); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; } .who .sum b.ag { color: var(--agent-ink); }
    .who .viewing { font: 600 11.5px/1 var(--font); color: var(--muted); white-space: nowrap; flex: none; }
    .who .sum small { display: block; font: 400 11.5px/1.3 var(--font); color: var(--muted); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
    .who .sum small.el { flex: none; }
    .thread-pin.onit, .thread-pin.onit:not(:disabled):hover { background: linear-gradient(90deg, var(--pin) 50%, #2f6f2a 50%); color: #fff; text-shadow: 0 0 2px #141413; }
    .who-live { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
    /* The working agent's token, right after the roster as part of it, and its short label in the agents' ink: its dot is the bar's one motion. The label goes first (it wraps out of sight, the button one line high), down to the token alone, before anything else in the bar gives way. */
    .topbar button.who-work:not(.primary) { order: -50; display: flex; flex-wrap: wrap; align-items: center; align-content: flex-start; column-gap: 5px; height: 26px; min-height: 0; overflow: hidden; flex: 0 500 auto; min-width: min-content; margin-left: -8px; padding: 0 6px 0 0; border: 0; border-radius: 13px; background: none; color: var(--agent-ink); font: 600 12.5px/26px var(--font); cursor: pointer; }
    .topbar button.who-work:not(.primary):not(:disabled):hover { background: var(--hover); }
    .who-work .wlab { white-space: nowrap; }
    /* While anyone works the roster's tokens are never cut: it keeps its width and the label beside it gives way. */
    .topbar.working .who { min-width: min-content; padding-right: 4px; }
    /* Wider than 900 px, while anyone works, Inbox drops its word (its name stays) and then the title's floor lowers, so the label stays before they do. */
    @media (min-width: 901px) {
      .topbar.working .inbox-link .word { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
      .topbar.working .ttl { min-width: min(180px, 15vw); }
    }
    /* The roster's working tokens hold still in the bar: the working agent's own token is its motion. */
    .topbar .who .tok.a.work::before { animation: none; }
    /* At phone width the pill shows only while someone works, clipped and giving way before the title does (the title's basis is 80px, theme.css), so the top bar never scrolls sideways; the more menu's People and agents item opens the people panel at any time. While anyone works the working agent's token stands in for the pill. */
    @media (max-width: 700px) { .who { height: 36px; padding: 0 5px; gap: 0; flex: 0 1000 auto; overflow: hidden; } .who .sum { display: none; } .who .viewing { padding: 0 5px 0 4px; } .topbar .who { display: none; } .topbar button.who-work:not(.primary) { margin-left: 0; } }
  }
</style>
