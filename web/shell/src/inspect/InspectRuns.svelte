<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Runs: every ClaxBot run on the clax the viewer may
  // see (`GET …/runs`: a thread's run is every reader's; a run of the
  // clax's agents, from its page or not, and an eval's trial, its person's
  // and an admin's), newest first, one row each: kind, agent, who it acts
  // for, how it ended, what it cost and when it started. A run open (`run`
  // in the address) shows its steps as the run panel does (RunSteps, over
  // a RunFeed, which follows a run that has not ended): the model's words,
  // each script with its calls, results, errors and logs.
  import { RunFeed } from "../bot/run-feed.svelte";
  import { ended, runCost } from "../bot/model";
  import RunSteps from "../bot/RunSteps.svelte";
  import { shownText } from "../caps/shown-text";
  import { runs } from "./api";
  import { type ClaxRun, runRows } from "./model";

  let { id, run, onRun }: { id: string; run: string | null; onRun(id: string | null): void } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let list = $state<ClaxRun[] | null>(null);
  $effect(() => {
    let gone = false;
    void runs(id).then(r => { if (gone) return; list = r?.runs ?? null; loaded = true; }, e => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; } });
    return () => { gone = true; };
  });
  const rows = $derived(runRows(list ?? [], new Date()));
  const open = $derived(run ? list?.find(r => r.id === run) ?? null : null);

  // The open run, followed while it has not ended.
  let feed = $state<RunFeed | null>(null);
  $effect(() => {
    const r = run;
    if (!r) { feed = null; return; }
    const f = new RunFeed(r);
    feed = f;
    f.start();
    return () => f.stop();
  });
  const shown = $derived(feed?.run ?? null);
  let now = $state(Date.now());
  $effect(() => {
    if (!shown || ended(shown)) return;
    now = Date.now();
    const t = setInterval(() => { now = Date.now(); }, 1000);
    return () => clearInterval(t);
  });
</script>

{#if run}
  <div class="irun">
    <button type="button" class="ghost iback" onclick={() => onRun(null)}>← All runs</button>
    {#if open}
      {@const row = rows.find(x => x.id === open.id)}
      <p class="ifacts">{row?.kind} run{#if open.agent}{" "}of <code>{shownText(open.agent)}</code>{/if} · for {row?.who} · {row?.ended} · {open.model}</p>
    {/if}
    {#if shown}<p class="ifacts">{runCost(shown)}</p>{/if}
    {#if feed?.error}<p class="ierr" role="alert">{feed.error}</p>{/if}
    <RunSteps run={shown} {now} empty={feed?.error ? null : shown ? "No steps yet." : "Loading the run…"} />
  </div>
{:else if !loaded}
  <p class="inone">Loading…</p>
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if !rows.length}
  <p class="inone">Nothing to show here.</p>
{:else}
  <ul class="iruns" aria-label="Runs">
    {#each rows as r (r.id)}
      <li>
        <button type="button" class="ghost" data-run={r.id} onclick={() => onRun(r.id)}>
          <span class="ik">{r.kind}</span>
          <span class="ia">{#if r.agent}<code>{shownText(r.agent)}</code>{:else}—{/if}</span>
          <span class="iw">{r.who}</span>
          <span class="ie">{r.ended}</span>
          <span class="ic">{r.cost}</span>
          <time datetime={r.at} title={new Date(r.at).toLocaleString()}>{r.when}</time>
        </button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .iruns { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border); }
  .iruns button { display: grid; grid-template-columns: 70px minmax(0, 1.2fr) minmax(0, 1fr) minmax(0, 1.4fr) 90px 80px; gap: 4px 12px; align-items: baseline; width: 100%; min-height: 0; padding: 9px 6px; border: 0; border-bottom: 1px solid var(--border); border-radius: 0; text-align: left; font: 13.5px var(--font); justify-content: stretch; }
  .iruns button:hover { background: var(--hover); }
  .ik { font-weight: 600; }
  .ia code { font: 12.5px var(--mono); overflow-wrap: anywhere; }
  .iw, .ie { overflow-wrap: anywhere; }
  .ic, time { color: var(--muted); font-size: 12.5px; font-variant-numeric: tabular-nums; }
  .irun { display: grid; gap: 8px; max-width: 760px; }
  .iback { justify-self: start; }
  .ifacts { margin: 0; color: var(--muted); font-size: 13px; overflow-wrap: anywhere; }
  .ifacts code { font: 12.5px var(--mono); }
  @media (max-width: 700px) { .iruns button { display: flex; flex-wrap: wrap; gap: 2px 10px; } .ie { flex-basis: 100%; } }
</style>
