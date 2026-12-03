<svelte:options css="injected" />

<script lang="ts">
  // The run panel (spec 2026-10-21-claxbot §11.3), beside the artifact (a
  // sheet at phone width): one ClaxBot run, live. Its narration, each script
  // as a card (its title, its code, every `clax` call it made with how it
  // went and how long it took, and its output), collapsed except the live
  // one and any that failed; the credits the run has spent and the week's
  // meter; Stop while it runs; a link to its events in the audit log; and,
  // once it stopped with an unpublished draft, Open the draft. A step that
  // stopped on a failed model call says how it failed: the provider's
  // answer to admins, and to the run's own person on their own key, sent
  // to check it under Settings → Your ClaxBot; on the instance's key, anyone but an admin gets
  // Clax's own message instead (`instance_problem`: nothing the provider
  // said, and the run's ID to quote to an admin), and the header says
  // ClaxBot could not use this Clax's model provider. Other runs of
  // the artifact are a choice away. Its head names the threads the run
  // answers (each one's first line, which shows it in the view), and a
  // polite live line says each step as it finishes. A run of one of the
  // clax's agents (request `other`) says which agent ran and on what
  // (AgentRunFacts, loaded for such a run only); a script step of a run on
  // a long-lived state names the parts it began with, read and committed,
  // by version, never a value; and the clax's long-lived states are listed
  // below the steps to whoever may use them (KeptStates, loaded with the
  // panel). Escape or Close closes it, and the focus goes back to what
  // opened it.
  import { onDestroy } from "svelte";
  import { refusal } from "../people/refusal";
  import { type BotRun, type RunEvent, type RunSummary, cancelRun } from "./api";
  import { credits, ended, meter, runCost, runStatus, stepLine } from "./model";
  import { shownText } from "../caps/shown-text";
  import { RunFeed } from "./run-feed.svelte";
  import { botView } from "./send.svelte";
  import Meter from "./Meter.svelte";
  import RunSteps from "./RunSteps.svelte";
  import { isAdmin, myRole } from "./me";

  type Hear = (ev: RunEvent, r: BotRun) => void;
  let { aid, runs, quotes = () => [], onThread, onStep, mine = () => true, feedFor = (id: string, h: Hear) => new RunFeed(id, undefined, h) }: {
    aid: string; runs: RunSummary[];
    /** The first lines of threads `ids`, as the view holds them. */
    quotes?: (ids: string[]) => { id: string; text: string }[];
    /** Shows thread `id` in the view. */
    onThread?: (id: string) => void;
    /** Hears each finished step and the run's end. */
    onStep?: Hear;
    /** Whether the run acts for this viewer, who may stop it; anyone else sees it read-only. */
    mine?: (r: BotRun) => boolean;
    feedFor?: (id: string, h: Hear) => RunFeed;
  } = $props();
  // The live line: the last step finished, in words.
  let said = $state("");
  const hear: Hear = (ev, r) => { said = stepLine(ev, r); onStep?.(ev, r); };
  let feed = $state<RunFeed | null>(null);
  let stopping = $state(false);
  let err = $state<string | null>(null);
  let panel: HTMLElement | undefined = $state();
  let head: HTMLElement | undefined = $state();
  // The runs' select shows the run shown (set here: options come and go).
  let pick: HTMLSelectElement | undefined = $state();
  $effect(() => { if (pick && botView.run && choices.length) pick.value = botView.run; });
  // The heading takes the focus as the panel opens on a run.
  $effect(() => { if (botView.run) head?.focus({ preventScroll: true }); });
  let back: HTMLElement | null = null;
  // One feed per run shown: a new run starts a new one.
  $effect(() => {
    const id = botView.run;
    if (!id) { feed = null; return; }
    back ??= document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const f = feedFor(id, hear);
    feed = f;
    stopping = false; err = null;
    f.start();
    return () => f.stop();
  });
  const run = $derived(feed?.run ?? null);
  // Each change of the run's state is told, for the runs listed beside it.
  let lastStatus = "";
  $effect(() => { const st = run?.status; if (st && st !== lastStatus) { lastStatus = st; botView.changes++; } });
  const live = $derived(!!run && !ended(run));
  // The clock a running turn's activity line counts from, ticking each
  // second while the run is live, so a long turn still shows it is working.
  let now = $state(Date.now());
  $effect(() => {
    if (!live) return;
    now = Date.now();
    const t = setInterval(() => { now = Date.now(); }, 1000);
    return () => clearInterval(t);
  });
  const week = $derived(botView.me?.enabled ? meter(botView.me.week) : null);
  // Whether the viewer is an admin, who is sent to Settings › Model provider when a
  // model call on the instance's key failed.
  let admin = $state(false);
  $effect(() => { const me = botView.me; let gone = false; void myRole(me).then(r => { if (!gone) admin = isAdmin(r); }, () => {}); return () => { gone = true; }; });
  const choices = $derived([...new Set([...(botView.run ? [botView.run] : []), ...botView.started, ...runs.map(r => r.id)])]);
  const label = (id: string) => { const r = runs.find(x => x.id === id); return r ? `${new Date(r.started_at).toLocaleString("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" })} · ${runStatus(r)}` : "This run"; };
  const what = $derived(!run ? "" : run.request === "brief" ? "Building from the brief" : run.request === "other" ? "An agent's run" : run.thread_ids.length === 1 ? "Answering one thread" : `Answering ${run.thread_ids.length} threads`);
  // The long-lived state the run's steps name.
  const stateName = $derived(run?.steps.find(s => s.kept)?.kept?.name ?? null);
  // An agent's run's facts, and the clax's long-lived states: each a part
  // of its own, loaded once it is needed.
  let Facts = $state<typeof import("./AgentRunFacts.svelte").default | null>(null);
  $effect(() => { if (run?.request === "other" && !Facts) void import("./AgentRunFacts.svelte").then(m => { Facts = m.default; }, () => {}); });
  let States = $state<typeof import("./KeptStates.svelte").default | null>(null);
  $effect(() => { if (botView.run && !States) void import("./KeptStates.svelte").then(m => { States = m.default; }, () => {}); });
  const answers = $derived(run ? quotes(run.thread_ids) : []);
  async function stop() {
    if (!run || stopping) return;
    stopping = true; err = null;
    try { await cancelRun(run.id); } catch (e) { err = refusal(e); stopping = false; }
  }
  function close() { botView.close(); back?.focus?.(); back = null; }
  const key = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); close(); } };
  onDestroy(() => feed?.stop());
</script>

{#if botView.run}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <aside class="runp" id="bot-run-panel" aria-labelledby="runp-h" bind:this={panel} onkeydown={key}>
    <header>
      <h2 id="runp-h" tabindex="-1" bind:this={head}>ClaxBot</h2>
      {#if run}<span class="st" class:on={live} role="status">{runStatus(run)}</span>{/if}
      <span class="sp"></span>
      {#if live && run && mine(run)}<button type="button" class="stop" disabled={stopping || run?.status === "stopping"} onclick={stop}>{stopping || run?.status === "stopping" ? "Stopping…" : "Stop"}</button>{/if}
      <button type="button" class="ghost" aria-label="Close the run panel" onclick={close}>Close</button>
    </header>
    {#if choices.length > 1}
      <label class="pick"><span>Run</span>
        <select bind:this={pick} onchange={e => botView.open(e.currentTarget.value)}>{#each choices as id (id)}<option value={id} selected={id === botView.run}>{label(id)}</option>{/each}</select>
      </label>
    {/if}
    {#if run}<p class="what">{what} · {run.model}{run.acting_for?.name ? ` · for ${run.acting_for.name}` : ""}</p>{/if}
    {#if run && !mine(run)}<p class="what">{run.acting_for?.name ?? "Someone else"}'s run: you can follow it, and only they can stop it.</p>{/if}
    {#if run && run.request === "other" && Facts}<Facts {aid} {run} {stateName} />{/if}
    {#if run && run.request !== "other" && stateName}<p class="what" data-state>On the long-lived state “{shownText(stateName)}”</p>{/if}
    {#if answers.length}
      <ul class="answers" aria-label="Threads it answers">
        {#each answers as q (q.id)}<li>{#if onThread}<button type="button" class="ghost" onclick={() => onThread(q.id)}>“{q.text}”</button>{:else}“{q.text}”{/if}</li>{/each}
      </ul>
    {/if}
    <p class="bot-sr" aria-live="polite">{said}</p>
    {#if err}<p class="err" role="alert">{err}</p>{/if}
    {#if feed?.error}<p class="err" role="alert">{feed.error}</p>{/if}
    <RunSteps {run} {now} {admin} empty={feed?.error ? null : run ? "Starting…" : "Loading the run…"} />
    {#if States}<States {aid} />{/if}
    {#if run?.draft && run.status === "stopped"}
      <p class="draft">Its changes so far are saved as a draft, not published. <a href={run.draft.url}>Open the draft</a></p>
    {/if}
    <footer>
      {#if run}<p class="cost">{runCost(run)}</p>{/if}
      <div class="wk">
        {#if week}<Meter m={week} small label="Your credits this week" /><span>{credits(week.spent)} / {credits(week.total)}</span>{/if}
        <a href={`/settings/audit?artifact=${encodeURIComponent(aid)}${botView.run ? `&q=${encodeURIComponent(botView.run)}` : ""}`}>Audit ↗</a>
      </div>
    </footer>
  </aside>
{/if}

<style>
  :global {
    .runp { position: fixed; z-index: 30; top: 60px; right: 0; bottom: 0; width: min(420px, 100vw); display: flex; flex-direction: column; gap: 8px; padding: 12px 14px; background: var(--raised); color: var(--fg); border-left: 1px solid var(--border-hover); box-shadow: var(--elev-lg); overflow-y: auto; overscroll-behavior: contain; font-size: 13.5px; }
    .runp header { display: flex; align-items: center; gap: 8px; }
    .runp h2 { margin: 0; font-size: 16px; }
    .runp h2:focus { outline: none; }
    .runp .sp { flex: 1; }
    .runp .st { font-size: 12px; color: var(--muted); }
    .runp .st.on { color: var(--agent-ink); font-weight: 600; }
    .runp .st.on::before { content: ""; display: inline-block; width: 7px; height: 7px; border-radius: 50%; background: var(--agent); margin-right: 6px; vertical-align: 1px; }
    .runp .stop { color: var(--danger); }
    .runp .pick { display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--muted); }
    .runp .pick select { flex: 1; min-width: 0; }
    .runp .what { margin: 0; font-size: 12.5px; color: var(--muted); overflow-wrap: anywhere; }
    .runp .answers { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
    .runp .answers li { font-size: 13px; overflow-wrap: anywhere; }
    .runp .answers button { width: 100%; justify-content: flex-start; text-align: start; white-space: normal; min-height: 28px; padding: 4px 6px; font-weight: 400; }
    .runp .bot-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
    .runp .muted { color: var(--muted); }
    .runp .err { margin: 0; color: var(--danger); font-size: 12.5px; }
    .runp .draft { margin: 0; padding: 8px 10px; border-radius: var(--radius-sm); background: var(--accent-tint); }
    .runp .draft a, .runp footer a { color: var(--accent-ink); font-weight: 600; text-decoration: underline; }
    .runp footer { margin-top: auto; padding-top: 8px; border-top: 1px solid var(--border); display: grid; gap: 6px; }
    .runp .cost { margin: 0; font-size: 12.5px; color: var(--muted); }
    .runp .wk { display: flex; align-items: center; gap: 8px; font-size: 12.5px; color: var(--muted); font-variant-numeric: tabular-nums; }
    .runp .wk .bmeter { flex: 1; }
    .runp .wk a { margin-left: auto; }
    @media (max-width: 700px) { .runp { top: 56px; width: 100vw; border-left: 0; padding: 12px var(--gutter); } }
  }
</style>
