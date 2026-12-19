<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Files: every file of a version as a tree (the
  // current version unless another is chosen, from every version, newest
  // first), and the file open: its stored contents as text with line
  // numbers, a raster image drawn from its bytes (an object URL of the
  // page's own image type), or, for anything else, its size and type. A
  // stored file is untrusted: its text is shown as text (each character
  // that reorders or hides text by its code point), never rendered, and
  // an SVG shows its source. Shown in a pane of the page, the open file
  // holds the pane's reveal until its contents are on screen (an image once
  // it is drawn); `pick` is the file the page is moving to, marked at once.
  import type { Version } from "../api";
  import { shownText } from "../caps/shown-text";
  import { holdReveal } from "../settings/first-data";
  import { versionRows } from "../view/version-rows";
  import { fileText, imageUrl } from "./api";
  import { type FileNode, bytesText, fileCount, fileTree, numbered, showAs } from "./model";
  import InspectWait from "./InspectWait.svelte";

  let { id, versions, current, version, file, pick = file, onFile, onVersion }: {
    id: string; versions: Version[]; current: number; version: number | null; file: string | null; pick?: string | null;
    onFile(path: string | null): void; onVersion(n: number): void;
  } = $props();
  const shown = $derived(version !== null && versions.some(v => v.n === version) ? version : current);
  const files = $derived(versions.find(v => v.n === shown)?.files ?? {});
  const tree = $derived(fileTree(files));
  const rows = $derived(versionRows({ versions, latest: current, shown, now: new Date(), threads: [], numbers: new Map(), me: null }));
  const meta = $derived(file !== null && Object.hasOwn(files, file) ? files[file] : null);
  const how = $derived(file !== null && meta ? showAs(file, meta) : null);

  // The open file's contents: its text, or an image's object URL (revoked when it is no longer shown).
  let text = $state<string | null>(null);
  let image = $state<string | null>(null);
  let failed = $state<string | null>(null);
  // svelte-ignore state_referenced_locally
  const reads = how?.as === "text" || how?.as === "image";
  // The pane shows once the open file's contents are on screen: its text, an image drawn, or why it could not be read.
  const drawn = reads ? holdReveal() : () => {};
  $effect(() => { if (text !== null || failed) drawn(); });
  $effect(() => {
    const [f, n, as, m] = [file, shown, how?.as, meta];
    text = null; image = null; failed = null;
    if (f === null || !m || (as !== "text" && as !== "image")) return;
    let gone = false;
    let made: string | null = null;
    const type = m.content_type.split(";")[0].trim().toLowerCase();
    (as === "text" ? fileText(id, n, f).then(t => { if (!gone) text = t; }) : imageUrl(id, n, f, type).then(u => { made = u; if (gone) URL.revokeObjectURL(u); else image = u; }))
      .catch((e: unknown) => { if (!gone) failed = `It could not be read: ${e instanceof Error ? e.message : String(e)}`; });
    return () => { gone = true; if (made) URL.revokeObjectURL(made); };
  });
  const lines = $derived(text === null ? [] : numbered(shownText(text)));
</script>

<div class="ifiles">
  <div class="itree">
    <label class="iver"><span>Version</span>
      <select value={shown} onchange={e => onVersion(Number(e.currentTarget.value))}>
        {#each rows as r (r.n)}<option value={r.n}>v{r.n}{r.n === current ? " · current" : ""} · {r.who} · {r.when}</option>{/each}
      </select>
    </label>
    <p class="icount">{fileCount(tree)} {fileCount(tree) === 1 ? "file" : "files"}</p>
    {#snippet branch(nodes: FileNode[])}
      <ul>
        {#each nodes as n (n.path)}
          <li>
            {#if n.kind === "dir"}
              <details open><summary>{shownText(n.name)}/</summary>{@render branch(n.children)}</details>
            {:else}
              <button type="button" class="ifile" aria-current={n.path === pick ? "true" : undefined} title={shownText(n.path)} onclick={() => onFile(n.path)}>{shownText(n.name)}<small>{bytesText(n.meta.size)}</small></button>
            {/if}
          </li>
        {/each}
      </ul>
    {/snippet}
    <nav aria-label="Files">{@render branch(tree)}</nav>
  </div>
  <div class="iview">
    {#if file === null}
      <p class="inone">Choose a file to see what is stored.</p>
    {:else if !meta}
      <p class="inone">v{shown} has no file “{shownText(file)}”.</p>
    {:else}
      <div class="ihead">
        <h3>{shownText(file)}</h3>
        <p>{meta.content_type} · {bytesText(meta.size)}{#if meta.sha256}{" · "}<span class="ihash" title={`sha256:${meta.sha256}`}>sha256:{meta.sha256.slice(0, 12)}</span>{/if}</p>
      </div>
      {#if failed}<p class="ierr" role="alert">{failed}</p>{/if}
      {#if how?.as === "text"}
        {#if text === null && !failed}<InspectWait />{/if}
        {#if text !== null}
          <div class="isrc" role="region" aria-label="Contents" tabindex="-1"><pre class="iln" aria-hidden="true">{lines.map(l => l.n).join("\n")}</pre><pre class="itx">{lines.map(l => l.text).join("\n")}</pre></div>
        {/if}
      {:else if how?.as === "image"}
        {#if image}<img class="iimg" src={image} alt={shownText(file)} onload={drawn} onerror={drawn} />{:else if !failed}<InspectWait />{/if}
      {:else}
        <p class="inone">{how?.note}</p>
      {/if}
    {/if}
  </div>
</div>

<style>
  .ifiles { display: grid; grid-template-columns: minmax(220px, 300px) minmax(0, 1fr); gap: 16px; align-items: start; }
  .itree { min-width: 0; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); padding: 10px; }
  .iver { display: grid; gap: 4px; font-size: 12.5px; color: var(--muted); }
  .iver select { width: 100%; min-width: 0; }
  .icount { margin: 8px 0 4px; font-size: 12px; color: var(--muted); }
  .itree ul { list-style: none; margin: 0; padding: 0 0 0 12px; }
  .itree nav > ul { padding-left: 0; }
  .itree summary { cursor: pointer; padding: 3px 4px; font: 500 13px var(--mono); overflow-wrap: anywhere; }
  .ifile { display: flex; width: 100%; justify-content: space-between; gap: 8px; min-height: 0; padding: 3px 6px; border: 0; border-radius: var(--radius-xs); background: none; font: 13px var(--mono); text-align: left; color: var(--fg); overflow-wrap: anywhere; }
  .ifile small { color: var(--muted); font: 11.5px var(--font); white-space: nowrap; }
  .ifile:hover { background: var(--hover); }
  .ifile[aria-current="true"] { background: var(--accent-tint); color: var(--agent-ink); }
  .iview { min-width: 0; }
  .ihead h3 { margin: 0; font: 600 14px var(--mono); overflow-wrap: anywhere; }
  .ihead p { margin: 4px 0 10px; color: var(--muted); font-size: 12.5px; }
  .ihash { font-family: var(--mono); }
  .isrc { display: flex; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); overflow: auto; max-height: 75vh; }
  .isrc pre { margin: 0; padding: 8px 10px; font: 12.5px/1.55 var(--mono); white-space: pre; }
  .iln { flex: none; text-align: right; color: var(--muted); background: var(--hover); border-right: 1px solid var(--border); user-select: none; }
  .itx { flex: 1; min-width: 0; }
  .iimg { display: block; max-width: 100%; height: auto; border: 1px solid var(--border); border-radius: var(--radius-sm); background: repeating-conic-gradient(var(--hover) 0 25%, transparent 0 50%) 0 0 / 16px 16px; }
  @media (max-width: 700px) { .ifiles { grid-template-columns: minmax(0, 1fr); } .isrc { max-height: none; } }
</style>
