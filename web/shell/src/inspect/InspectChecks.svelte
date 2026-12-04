<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Checks: the current version's checks on new builds
  // (`GET …/versions/<n>/checks`), and every proposed version the viewer
  // may read (`GET …/candidates`), newest first. One open (`cand` in the
  // address) shows its checks (each with its result and what it cost), why
  // it was refused, and its files compared with its base version, a file
  // open showing what changed, line by line. Everything shown is the
  // pack's and the publisher's text: shown as text.
  import { type Version, getToken } from "../api";
  import { shownText } from "../caps/shown-text";
  import { lineDiff } from "../ui/line-diff";
  import { type CandidateBrief, type CandidateFull, type Check, candidateFileUrl, candidateLine, checkLine, costText, reasonText, whoProposed } from "../view/candidates-model";
  import { candidate, candidateFileText, candidates, fileText, versionChecks } from "./api";
  import { bytesText, changeOf, comparedFiles } from "./model";

  let { id, versions, current, candidate: open, file, onCandidate, onFile }: {
    id: string; versions: Version[]; current: number; candidate: string | null; file: string | null;
    onCandidate(id: string | null): void; onFile(path: string | null): void;
  } = $props();

  // The owner's shell holds the token: their own proposals read "you".
  let owner = $state(false);
  void getToken().then(t => { owner = !!t; });
  const viewer = $derived({ me: null, owner });
  let list = $state<CandidateBrief[] | null>(null);
  let own = $state<Check[] | null>(null);
  let full = $state<CandidateFull | null>(null);
  let error = $state<string | null>(null);
  const fail = (e: unknown) => { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; };
  $effect(() => {
    let gone = false;
    void candidates(id).then(r => { if (!gone) list = r?.candidates ?? []; }, fail);
    void versionChecks(id, current).then(r => { if (!gone) own = r?.checks ?? []; }, fail);
    return () => { gone = true; };
  });
  $effect(() => {
    const c = open;
    full = null;
    if (!c) return;
    let gone = false;
    void candidate(id, c).then(r => { if (!gone) full = r?.candidate ?? null; }, fail);
    return () => { gone = true; };
  });

  // The open candidate's files against its base's.
  const base = $derived(full ? (versions.find(v => v.n === full!.base)?.files ?? {}) : {});
  const listed = $derived(full ? Object.entries(comparedFiles(full.files, base)).sort(([a], [b]) => a.localeCompare(b)) : []);
  let diff = $state<{ before: string; after: string } | null>(null);
  $effect(() => {
    const c = full;
    const f = file;
    diff = null;
    if (!c || !f || !c.files_kept) return;
    let gone = false;
    const before = Object.hasOwn(base, f) ? fileText(id, c.base, f) : Promise.resolve("");
    const after = Object.hasOwn(c.files, f) ? candidateFileText(c, f) : Promise.resolve("");
    void Promise.all([before, after]).then(([b, a]) => { if (!gone) diff = { before: b, after: a }; }, fail);
    return () => { gone = true; };
  });
  const lines = $derived(diff ? lineDiff(diff.before, diff.after) : []);
  const mark = { same: "  ", del: "- ", add: "+ " } as const;
</script>

{#snippet checkRows(checks: Check[])}
  <ul class="ichecks">
    {#each checks as k (k.id)}
      <li class={["icheck", k.state]}>
        <span class="ist">{k.state}</span>
        <span>{shownText(checkLine(k))}{#if costText(k)}<small> · {costText(k)}</small>{/if}</span>
        {#if k.failing.length}<span class="ifail">Did not pass: {k.failing.map(f => shownText(f.name)).join(", ")}</span>{/if}
        {#if k.failing_withheld}<span class="ifail">Its failing cases are withheld from you.</span>{/if}
      </li>
    {/each}
  </ul>
{/snippet}

{#if error}<p class="ierr" role="alert">{error}</p>{/if}
{#if open}
  <div class="icand">
    <button type="button" class="ghost iback" onclick={() => onCandidate(null)}>← All checks</button>
    {#if full}
      {@const line = candidateLine(full, whoProposed(full.person, viewer))}
      <p class="ifacts">{line.title} on v{full.base} · {line.sub}</p>
      {#if full.state === "refused"}<p class="ifacts">Not published: {reasonText(full.reason)}.</p>{/if}
      <h3>Checks</h3>
      {#if full.checks.length}{@render checkRows(full.checks)}{:else}<p class="inone">No checks.</p>{/if}
      <h3>{full.state === "published" ? "Its files" : "Its branch's files"}, compared with v{full.base}</h3>
      {#if !full.files_kept}<p class="inone">Its branch is no longer kept.</p>{/if}
      <ul class="icfiles">
        {#each listed as [path, meta] (path)}
          {@const ch = changeOf(base[path], full.files[path])}
          <li class={["icfile", ch]}>
            <button type="button" class="ghost" disabled={!full.files_kept || ch === "same"} onclick={() => onFile(path)} aria-current={file === path ? "true" : undefined}>{shownText(path)}</button>
            <small>{ch} · {bytesText(meta.size)}</small>
            {#if full.files_kept && Object.hasOwn(full.files, path)}<a href={candidateFileUrl(full, path)} target="_blank" rel="noopener">raw</a>{/if}
          </li>
        {/each}
      </ul>
      {#if file && diff}
        <pre class="idiff" aria-label={`What changed in ${file}`}>{#each lines as l, i (i)}<span class={l.kind}>{mark[l.kind]}{l.text}
</span>{/each}</pre>
      {/if}
    {:else}
      <p class="inone">Loading…</p>
    {/if}
  </div>
{:else}
  <h3>This version's checks</h3>
  {#if own === null}<p class="inone">Loading…</p>{:else if own.length}{@render checkRows(own)}{:else}<p class="inone">v{current} has not been checked again on another build.</p>{/if}
  <h3>Proposed versions</h3>
  {#if list === null}
    <p class="inone">Loading…</p>
  {:else if list.length === 0}
    <p class="inone">None: every version so far was published as it was proposed.</p>
  {:else}
    <ul class="icands">
      {#each list as c (c.id)}
        {@const line = candidateLine(c, whoProposed(c.person, viewer))}
        <li class={["icandrow", line.tone]}>
          <button type="button" class="ghost" onclick={() => onCandidate(c.id)}>{line.title} on v{c.base}</button>
          <small>{line.sub}</small>
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  .ichecks, .icands, .icfiles { list-style: none; margin: 0; padding: 0; }
  .icheck, .icandrow, .icfile { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; padding: 7px 0; border-bottom: 1px solid var(--border); font-size: 13.5px; min-width: 0; }
  .ist { font: 600 11px var(--font); text-transform: uppercase; color: var(--muted); min-width: 92px; }
  .icheck.passed .ist { color: var(--success, var(--accent-ink)); }
  .icheck.failed .ist, .icheck.inconclusive .ist, .ifail, .icandrow.refused small { color: var(--danger); }
  .ifail { flex-basis: 100%; font-size: 12.5px; }
  small { color: var(--muted); }
  .ifacts { margin: 8px 0; color: var(--muted); font-size: 13px; overflow-wrap: anywhere; }
  .icfile button { overflow-wrap: anywhere; text-align: left; }
  .icfile.same button { color: var(--muted); }
  .idiff { margin: 10px 0; padding: 10px; background: var(--card); border: 1px solid var(--border); border-radius: var(--radius); overflow: auto; font: 12.5px/1.45 var(--mono, monospace); }
  .idiff .del { color: var(--danger); }
  .idiff .add { color: var(--accent-ink); }
</style>
