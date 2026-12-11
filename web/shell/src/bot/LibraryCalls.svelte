<svelte:options css="injected" />

<script lang="ts">
  // What a pack's library did for one call of a script, under the call's
  // row in the run's steps (RunSteps): collapsed to a count, opening to its
  // inner calls (a dependency's indented below the call that made it), its
  // console lines and the compute charged. Every string is shown as text.
  import type { CallLibrary } from "./api";
  import { libraryLines } from "./library";

  let { library }: { library: CallLibrary } = $props();
  const l = $derived(libraryLines(library));
</script>

<details class="lib">
  <summary>{l.summary}</summary>
  {#if l.lines.length}
    <ul class="inner" aria-label="Inner calls">
      {#each l.lines as x, i (i)}<li class:bad={!x.ok} style:padding-left={`${x.depth * 14}px`}><span aria-label={x.ok ? "ok" : "failed"}>{x.ok ? "✓" : "✗"}</span> <code>{x.op}</code>{#if x.named}{" "}<span class="tg">{x.named}</span>{/if}{#if x.error}{" "}<span class="ce">{x.error}</span>{/if}</li>{/each}
    </ul>
  {/if}
  {#if l.logs.length}<pre aria-label="Library logs">{l.logs.join("\n")}</pre>{/if}
  {#if l.compute}<p class="cp">{l.compute}</p>{/if}
</details>

<style>
  .lib { flex-basis: 100%; min-width: 0; margin: 2px 0 4px 18px; border: 0; background: none; font-size: 12px; }
  .lib summary { display: list-item; padding: 0; color: var(--muted); cursor: pointer; }
  .inner { list-style: none; margin: 4px 0 0; padding: 0; display: grid; gap: 2px; }
  .inner li { display: flex; flex-wrap: wrap; gap: 0 6px; align-items: baseline; }
  .inner li > span:first-child { color: var(--agent-ink); }
  .inner li.bad > span:first-child, .ce { color: var(--danger); }
  .inner code { font: 12px var(--mono); }
  .tg { color: var(--muted); overflow-wrap: anywhere; min-width: 0; }
  .lib pre { margin: 4px 0 0; max-height: 160px; }
  .cp { margin: 4px 0 0; color: var(--muted); font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
</style>
