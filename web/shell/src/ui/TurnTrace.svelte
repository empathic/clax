<svelte:options css="injected" />

<script lang="ts">
  // Bounded Toolpath turn snippet drawer (GitHub issue #8), loaded lazily when
  // a viewer clicks "Turn trace" on an agent comment or thread resolution.
  import type { TurnSnippet } from "../threads";
  import { ApiError, readJson, reasonText } from "../trouble";

  let { aid, tid, cid }: { aid: string; tid: string; cid?: string } = $props();
  let phase = $state<"loading" | "ready" | "error">("loading");
  let snippet = $state<TurnSnippet | null>(null);
  let err = $state("");

  const githubHref = (url?: string): string | null =>
    url && url.startsWith("https://github.com/") ? url : null;

  $effect(() => {
    let alive = true;
    const url = `/api/artifacts/${encodeURIComponent(aid)}/threads/${encodeURIComponent(tid)}/toolpath${
      cid ? `?comment_id=${encodeURIComponent(cid)}` : ""
    }`;
    phase = "loading";
    err = "";
    void fetch(url)
      .then(r => readJson<TurnSnippet>(r))
      .then(
        data => {
          if (!alive) return;
          snippet = data;
          phase = "ready";
        },
        x => {
          if (!alive) return;
          err = x instanceof ApiError && x.status === 404 ? "Turn trace unavailable." : reasonText(x);
          phase = "error";
        },
      );
    return () => { alive = false; };
  });
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="tt-box" data-testid="turn-trace" onclick={e => e.stopPropagation()}>
  {#if phase === "loading"}
    <p class="tt-msg">Loading turn trace…</p>
  {:else if phase === "error"}
    <p class="tt-msg tt-err" role="status">{err}</p>
  {:else if !snippet || snippet.steps.length === 0}
    <p class="tt-msg">No turn steps recorded.</p>
  {:else}
    <ol class="tt-list" aria-label="Toolpath turn trace">
      {#each snippet.steps as step (step.id)}
        <li class="tt-step">
          <span class="tt-sum">{step.summary}</span>
          <span class="tt-meta">
            <span class="tt-actor">{step.actor.label}</span>
            <code class="tt-id">{step.id}</code>
            {#if step.refs?.length}
              {#each step.refs as ref (ref.href)}
                {@const safeUrl = githubHref(ref.url)}
                {#if safeUrl}
                  <a class="tt-ref" href={safeUrl} target="_blank" rel="noopener noreferrer">{ref.href}</a>
                {:else}
                  <code class="tt-ref">{ref.href}</code>
                {/if}
              {/each}
            {/if}
          </span>
        </li>
      {/each}
    </ol>
    {#if snippet.truncated}
      <p class="tt-msg">Showing latest {snippet.steps.length} of {snippet.total} steps.</p>
    {/if}
  {/if}
</div>

<style>
  .tt-box { margin-top: 6px; padding: 8px 10px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--bg); text-align: left; font-size: 12px; color: var(--fg); }
  .tt-msg { margin: 0; color: var(--muted); font-size: 11.5px; }
  .tt-err { color: var(--danger, #c0392b); }
  .tt-list { list-style: none; margin: 0; padding: 0; display: grid; gap: 6px; }
  .tt-step { display: grid; gap: 2px; padding-left: 8px; border-left: 2px solid var(--border-strong); }
  .tt-sum { font-weight: 500; line-height: 1.35; }
  .tt-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; color: var(--muted); font-size: 11px; }
  .tt-id, .tt-ref { font-family: var(--mono); font-size: 10.5px; }
  .tt-ref { color: var(--agent-ink); text-decoration: none; overflow-wrap: anywhere; }
  a.tt-ref:hover { text-decoration: underline; }
</style>
