<svelte:options css="injected" />

<script lang="ts">
  // What the run panel says of a run of a clax's agent (docs/contract.md,
  // "Runs of a pack's agent"), loaded by the panel only for a run whose
  // request is `other`: which agent or variant ran (with the variant's
  // version and the hash of the copy it kept), its kind, its model and
  // tier, the packs it was bound to (each hash short, in full on demand),
  // the packs left out and why, the long-lived state it was started on,
  // and, once it finished, its result. It reads `GET
  // /api/artifacts/<id>/agent-runs/<run>` when shown and again when the
  // run ends; a refusal is said as it is, never retried. What the view
  // does not give is not shown. Every text of it is shown as text, its
  // hiding and reordering characters by their code points.
  import { shortHash, shownText } from "../caps/shown-text";
  import { refusal } from "../people/refusal";
  import { agentWords, leftOutWords, resultText, tierWords } from "./agent-run";
  import { type AgentRun, type BotRun, Refused, getAgentRun } from "./api";
  import { ended } from "./model";

  let { aid, run, stateName = null }: {
    aid: string; run: BotRun;
    /** The long-lived state the run's steps name, when the view does not. */
    stateName?: string | null;
  } = $props();
  let view = $state<AgentRun | null>(null);
  let unknown = $state(false);
  let err = $state<string | null>(null);
  const id = $derived(run.id);
  const done = $derived(ended(run));
  $effect(() => {
    const rid = id;
    void done;
    let gone = false;
    getAgentRun(aid, rid).then(r => {
      if (gone) return;
      view = r.run; unknown = false; err = null;
    }, x => {
      if (gone) return;
      if (x instanceof Refused && x.status === 404) unknown = true;
      else err = refusal(x);
    });
    return () => { gone = true; };
  });
  const kept = $derived(view?.kept ?? stateName);
  const hasResult = $derived(view?.result !== undefined && view?.result !== null);
</script>

<section class="arun" aria-label="The agent's run">
  {#if err}<p class="err" role="alert">{err}</p>{/if}
  {#if unknown}
    <p class="what">Clax cannot say which agent this run is of.</p>
  {:else if view}
    <dl>
      <dt>Agent</dt><dd data-agent>{agentWords(view)}</dd>
      {#if view.variant}
        <dt>Variant copy</dt>
        <dd data-variant>
          <details class="hash"><summary aria-label={`Hash ${shortHash(view.variant.sha256)}: show it in full`}><code>{shortHash(view.variant.sha256)}</code></summary><code class="full">{shownText(view.variant.sha256)}</code></details>
        </dd>
      {/if}
      {#if view.kind}<dt>Kind</dt><dd><code>{shownText(view.kind)}</code></dd>{/if}
      <dt>Model</dt><dd data-model>{tierWords(view.tier, view.model)}</dd>
      {#if view.packs}
        <dt>Bound to</dt>
        <dd>
          <ul aria-label="Packs it was bound to">
            {#each view.packs as p (p.name)}
              <li data-pack={p.name}>
                <span>“{shownText(p.name)}” at</span>
                <details class="hash"><summary aria-label={`Hash ${shortHash(p.hash)}: show it in full`}><code>{shortHash(p.hash)}</code></summary><code class="full">{shownText(p.hash)}</code></details>
              </li>
            {:else}
              <li class="muted">No pack</li>
            {/each}
          </ul>
        </dd>
      {/if}
      {#if view.packs_left_out?.length}
        <dt>Left out</dt>
        <dd><ul aria-label="Packs left out">{#each view.packs_left_out as p (p.name)}<li data-left-out={p.name}>{leftOutWords(p)}</li>{/each}</ul></dd>
      {/if}
      {#if kept}<dt>State</dt><dd data-state>“{shownText(kept)}”</dd>{/if}
    </dl>
    {#if hasResult}
      <p class="who">Its result</p>
      <pre class="out" aria-label="Result">{resultText(view.result)}</pre>
    {/if}
  {/if}
</section>

<style>
  :global {
    .runp .arun { display: grid; gap: 6px; }
    .runp .arun dl { margin: 0; display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: 3px 10px; font-size: 12.5px; }
    .runp .arun dt { color: var(--muted); }
    .runp .arun dd { margin: 0; overflow-wrap: anywhere; min-width: 0; }
    .runp .arun ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
    .runp .arun li { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 6px; }
    .runp .arun code { font: 12px var(--mono); overflow-wrap: anywhere; }
    .runp .arun .hash { display: inline; border: 0; background: none; }
    .runp .arun .hash summary { display: inline; padding: 0; cursor: pointer; text-decoration: underline dotted; }
    .runp .arun .hash summary:focus-visible { outline: 2px solid var(--focus); outline-offset: 1px; }
    .runp .arun .hash .full { display: block; user-select: all; }
    .runp .arun pre { margin: 0; }
    .runp .arun .muted { color: var(--muted); }
  }
</style>
