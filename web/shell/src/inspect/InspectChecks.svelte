<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Checks: the current version's checks on new builds
  // (`GET …/versions/<n>/checks`), and every proposed version the viewer
  // may read (`GET …/candidates`), newest first. One open (`cand` in the
  // address) shows its checks (each with its result and what it cost), why
  // it was refused, and its files compared with its base version, a file
  // open showing what changed, line by line, as Files compares two versions
  // (FileDiff). A base file the candidate lists no longer may be withheld
  // from the reader rather than removed: when files are withheld, it says
  // so and never calls such a file removed. Everything shown is the pack's
  // and the publisher's text: shown as text. The list and the open
  // candidate follow the artifact's events while the page is open.
  import { type Version, getToken } from "../api";
  import { shownText } from "../caps/shown-text";
  import type { EventStream } from "../stream";
  import { type CandidateBrief, type CandidateEvent, type CandidateFull, type Check, candidateFileUrl, candidateLine, checkLine, costText, onCandidateEvent, reasonText, whoProposed } from "../view/candidates-model";
  import { candidate, candidateFileText, candidates, fileText, versionChecks } from "./api";
  import FileDiff from "./FileDiff.svelte";
  import { bytesText, candidateChangeOf, comparedFiles } from "./model";

  let { id, versions, current, candidate: open, file, onCandidate, onFile, stream = null }: {
    id: string; versions: Version[]; current: number; candidate: string | null; file: string | null;
    onCandidate(id: string | null): void; onFile(path: string | null): void;
    /** The page's event stream: the list and the open candidate follow the artifact's `candidate` events. */
    stream?: Pick<EventStream, "watch"> | null;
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
  // Each read takes a ticket; an answer older than the newest change (a
  // later read, or an event applied since it started) is dropped.
  let listTicket = 0;
  let listReading = false;
  let fullTicket = 0;
  function readList(aid: string) {
    const t = ++listTicket;
    listReading = true;
    void candidates(aid).then(r => { if (t === listTicket) { listReading = false; list = r?.candidates ?? []; } }, e => { if (t === listTicket) { listReading = false; fail(e); } });
  }
  function readFull(aid: string, c: string) {
    const t = ++fullTicket;
    void candidate(aid, c).then(r => { if (t === fullTicket) full = r?.candidate ?? null; }, e => { if (t === fullTicket) fail(e); });
  }
  $effect(() => {
    readList(id);
    let gone = false;
    void versionChecks(id, current).then(r => { if (!gone) own = r?.checks ?? []; }, fail);
    return () => { gone = true; listTicket++; };
  });
  $effect(() => {
    const c = open;
    full = null;
    if (c) readFull(id, c);
    return () => { fullTicket++; };
  });
  // Live: a candidate event moves the list's line as the version menu's
  // does (`onCandidateEvent`) and reads the open candidate again when it
  // names it (a check decided, or the candidate settled); a reconnect reads
  // both again.
  $effect(() => {
    const aid = id;
    if (!stream) return;
    return stream.watch([`artifact:${aid}`], e => {
      if (e.type === "candidate") {
        const ev = e as unknown as CandidateEvent;
        const { next, reread } = list ? onCandidateEvent(list, ev, listReading) : { next: null, reread: true };
        if (next) { listTicket++; listReading = false; list = next; }
        if (reread) readList(aid);
        if (open === ev.candidate_id) readFull(aid, open);
      } else if (e.type === "ready" || e.type === "resync") {
        readList(aid);
        if (open) readFull(aid, open);
      }
    });
  });

  // The open candidate's files against its base's.
  const base = $derived(full ? (versions.find(v => v.n === full!.base)?.files ?? {}) : {});
  const listed = $derived(full ? Object.entries(comparedFiles(full.files, base)).sort(([a], [b]) => a.localeCompare(b)) : []);
  const withheld = $derived(full?.files_withheld ?? 0);
  const changeAt = (c: CandidateFull, path: string) =>
    candidateChangeOf(Object.hasOwn(base, path) ? base[path] : undefined, Object.hasOwn(c.files, path) ? c.files[path] : undefined, c.files_withheld ?? 0);
  // The open file, compared when it is one of the list's and may be opened.
  const opened = $derived(full && file !== null && full.files_kept && listed.some(([p]) => p === file) && !["same", "withheld"].includes(changeAt(full, file)) ? file : null);
  const readSide = (c: CandidateFull, f: string) => (side: "before" | "after") => (side === "before" ? fileText(id, c.base, f) : candidateFileText(c, f));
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
      {#if withheld > 0}<p class="ifacts" data-withheld>{withheld} {withheld === 1 ? "file of it is" : "files of it are"} withheld from you.</p>{/if}
      <ul class="icfiles">
        {#each listed as [path, meta] (path)}
          {@const ch = changeAt(full, path)}
          <li class={["icfile", ch]}>
            <button type="button" class="ghost" disabled={!full.files_kept || ch === "same" || ch === "withheld"} onclick={() => onFile(path)} aria-current={file === path ? "true" : undefined}>{shownText(path)}</button>
            <small>{ch === "withheld" ? "withheld or removed" : ch} · {bytesText(meta.size)}</small>
            {#if full.files_kept && Object.hasOwn(full.files, path)}<a href={candidateFileUrl(full, path)} target="_blank" rel="noopener">raw</a>{/if}
          </li>
        {/each}
      </ul>
      {#if opened}
        <div class="icdiff"><FileDiff path={opened} before={Object.hasOwn(base, opened) ? base[opened] : undefined} after={Object.hasOwn(full.files, opened) ? full.files[opened] : undefined} read={readSide(full, opened)} label={`What changed in ${shownText(opened)}`} /></div>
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
  .icfile.same button, .icfile.withheld button { color: var(--muted); }
  .icdiff { margin: 10px 0; }
</style>
