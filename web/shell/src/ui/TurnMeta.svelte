<svelte:options css="injected" />

<script lang="ts">
  // Sanitized git turn metadata pills and lazy TurnTrace toggle (GitHub issue #8).
  // Loaded dynamically by ThreadCard only when a comment or resolution carries `turn`.
  import type { TurnMeta } from "../threads";

  let { aid, tid, cid, turn }: { aid: string; tid: string; cid?: string; turn: TurnMeta } = $props();
  let open = $state(false);
  const sha = $derived(turn.commit ? `${turn.commit.slice(0, 7)}${turn.dirty ? "*" : ""}` : null);
  const repoHref = $derived(turn.repo_url?.startsWith("https://github.com/") ? turn.repo_url : null);
  const commitHref = $derived(turn.commit_url?.startsWith("https://github.com/") ? turn.commit_url : null);
</script>

{#if turn.repo || turn.branch || sha || turn.has_trace}
  <div class="turn-row" data-testid="turn-meta">
    {#if turn.repo}{#if repoHref}<a class="tp" href={repoHref} target="_blank" rel="noopener noreferrer" onclick={e => e.stopPropagation()}>{turn.repo}</a>{:else}<span class="tp">{turn.repo}</span>{/if}{/if}
    {#if turn.branch}<span class="tp">{turn.branch}</span>{/if}
    {#if sha}{#if commitHref}<a class="tp tc" href={commitHref} target="_blank" rel="noopener noreferrer" onclick={e => e.stopPropagation()}>{sha}</a>{:else}<span class="tp tc">{sha}</span>{/if}{/if}
    {#if turn.has_trace}<button type="button" class="tt-btn" aria-expanded={open} onclick={e => { e.stopPropagation(); open = !open; }}>{open ? "Hide trace" : "Turn trace"}</button>{/if}
  </div>
  {#if open}{#await import("./TurnTrace.svelte") then { default: TurnTrace }}<TurnTrace {aid} {tid} {cid} />{/await}{/if}
{/if}

<style>
  .turn-row { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; margin-top: 4px; font-size: 11px; color: var(--muted); }
  :global(.msg.agent) .turn-row { justify-content: flex-end; }
  .tp { padding: 0 6px; border-radius: var(--radius-xs); background: var(--hover); border: 1px solid var(--border); color: var(--muted); text-decoration: none; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  a.tp:hover { color: var(--fg); border-color: var(--border-hover); }
  .tc { font-family: var(--mono); }
  .tt-btn { background: none; border: 1px solid var(--border); border-radius: var(--radius-xs); padding: 0 6px; min-height: 0; font: 500 11px/18px var(--font); color: var(--muted); cursor: pointer; }
  .tt-btn:hover { color: var(--fg); border-color: var(--border-hover); }
</style>
