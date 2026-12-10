<svelte:options css="injected" />

<script lang="ts">
  // One file compared between two sides (two versions in Files, a proposed
  // version and its base in Checks), line by line. Only text is compared:
  // a side that is not text, or too large to show (`showAs`), is said and
  // never read. A side that lacks the file reads as empty, so the file is
  // all added or all removed. A stored file is untrusted: its lines are
  // shown as text, each character that reorders or hides text by its code
  // point (`shownText`).
  import type { FileMeta } from "../api";
  import { shownText } from "../caps/shown-text";
  import { lineDiff } from "../ui/line-diff";
  import { showAs } from "./model";

  let { path, before, after, read, label }: {
    path: string;
    /** The file on each side, undefined where that side lacks it. */
    before: FileMeta | undefined; after: FileMeta | undefined;
    /** Reads a side's text (called only for a side that has the file). */
    read(side: "before" | "after"): Promise<string>;
    /** The accessible name of the comparison. */
    label: string;
  } = $props();

  const isText = (m: FileMeta | undefined) => !m || showAs(path, m).as === "text";
  const unlike = $derived(!isText(before) || !isText(after)
    ? "Only text is compared: this file is not text, or is too large to show, in one of the two versions." : null);
  let diff = $state<{ before: string; after: string } | null>(null);
  let failed = $state<string | null>(null);
  $effect(() => {
    const [b, a, no, r] = [before, after, unlike, read];
    diff = null; failed = null;
    if (no || (!b && !a)) return;
    let gone = false;
    void Promise.all([b ? r("before") : Promise.resolve(""), a ? r("after") : Promise.resolve("")]).then(
      ([x, y]) => { if (!gone) diff = { before: x, after: y }; },
      e => { if (!gone) failed = `It could not be compared: ${e instanceof Error ? e.message : String(e)}`; },
    );
    return () => { gone = true; };
  });
  const lines = $derived(diff ? lineDiff(diff.before, diff.after) : []);
  const mark = { same: "  ", del: "- ", add: "+ " } as const;
</script>

{#if unlike}
  <p class="inone">{unlike}</p>
{:else if failed}
  <p class="ierr" role="alert">{failed}</p>
{:else if !diff}
  <p class="inone">Loading…</p>
{:else}
  {#if diff.before === diff.after}<p class="inone">No line changed.</p>{/if}
  <div class="isrc" role="region" aria-label={label} tabindex="-1"><pre class="idiff">{#each lines as l, i (i)}<span class={l.kind}>{mark[l.kind]}{shownText(l.text)}</span>{/each}</pre></div>
{/if}

<style>
  .isrc { display: flex; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); overflow: auto; max-height: 75vh; }
  .idiff { flex: 1; min-width: 0; margin: 0; padding: 8px 10px; font: 12.5px/1.55 var(--mono); white-space: pre; }
  .idiff span { display: block; }
  .idiff .add { background: var(--tag-green-bg); color: var(--tag-green-fg); }
  .idiff .del { background: var(--tag-red-bg); color: var(--tag-red-fg); }
  @media (max-width: 700px) { .isrc { max-height: none; } }
</style>
