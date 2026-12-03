<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Files: every file of a version as a tree (the
  // current version unless another is chosen, from every version, newest
  // first), and the file open: its stored contents as text with line
  // numbers, a raster image drawn from its bytes (an object URL of the
  // page's own image type), or, for anything else, its size and type.
  // "Compare with" another version lists the files of both, each marked
  // added, removed or changed from that version to the one shown, and
  // shows the open file as a line diff between the two (a file absent on
  // one side is all added or all removed); only text is compared. A stored
  // file is untrusted: its text is shown as text (each character that
  // reorders or hides text by its code point), never rendered, and an SVG
  // shows its source.
  import type { FileMeta, Version } from "../api";
  import { shownText } from "../caps/shown-text";
  import { lineDiff } from "../ui/line-diff";
  import { versionRows } from "../view/version-rows";
  import { fileText, imageUrl } from "./api";
  import { type Change, type FileNode, bytesText, changeOf, comparedFiles, fileCount, fileTree, numbered, showAs } from "./model";

  let { id, versions, current, version, compare, file, onFile, onVersion, onCompare }: {
    id: string; versions: Version[]; current: number; version: number | null; compare: number | null; file: string | null;
    onFile(path: string | null): void; onVersion(n: number): void; onCompare(n: number | null): void;
  } = $props();
  const shown = $derived(version !== null && versions.some(v => v.n === version) ? version : current);
  const files = $derived(versions.find(v => v.n === shown)?.files ?? {});
  // The version compared with, when it is one there is and not the one shown.
  const other = $derived(compare !== null && compare !== shown ? (versions.find(v => v.n === compare) ?? null) : null);
  const before = $derived(other?.files ?? {});
  const tree = $derived(fileTree(other ? comparedFiles(files, before) : files));
  const rows = $derived(versionRows({ versions, latest: current, shown, now: new Date(), threads: [], numbers: new Map(), me: null }));
  const has = (f: Record<string, FileMeta>, p: string | null): p is string => p !== null && Object.hasOwn(f, p);
  const meta = $derived(has(files, file) ? files[file] : null);
  const how = $derived(file !== null && meta ? showAs(file, meta) : null);
  const change = (path: string): Change => changeOf(before[path], files[path]);
  const CHANGE_WORDS: Record<Change, string> = { added: "added", removed: "removed", changed: "changed", same: "", unknown: "" };

  // The open file's contents: its text, or an image's object URL (revoked when it is no longer shown).
  let text = $state<string | null>(null);
  let image = $state<string | null>(null);
  let failed = $state<string | null>(null);
  $effect(() => {
    const [f, n, as, m] = [file, shown, how?.as, meta];
    text = null; image = null; failed = null;
    if (f === null || !m || (as !== "text" && as !== "image")) return;
    let gone = false;
    let made: string | null = null;
    const type = m.content_type.split(";")[0].trim().toLowerCase();
    (as === "text" ? fileText(id, n, f).then(t => { if (!gone) text = t; }) : imageUrl(id, n, f, type).then(u => { made = u; if (gone) URL.revokeObjectURL(u); else image = u; }))
      .catch(e => { if (!gone) failed = `It could not be read: ${e instanceof Error ? e.message : String(e)}`; });
    return () => { gone = true; if (made) URL.revokeObjectURL(made); };
  });
  const lines = $derived(text === null ? [] : numbered(shownText(text)));

  // The comparison of the open file: each side's text ("" where the side
  // lacks the file), loaded once both are; null while either loads, and
  // `unlike` says why it is not compared (a side that is not text).
  const sideText = (f: Record<string, FileMeta>, p: string) => (has(f, p) ? showAs(p, f[p]).as === "text" : true);
  const unlike = $derived(other && file !== null && (has(files, file) || has(before, file)) && !(sideText(files, file) && sideText(before, file))
    ? "Only text is compared: this file is not text, or is too large to show, in one of the two versions." : null);
  let diff = $state<{ before: string; after: string } | null>(null);
  let diffFailed = $state<string | null>(null);
  $effect(() => {
    const [f, o, n, a, b, no] = [file, other, shown, files, before, unlike];
    diff = null; diffFailed = null;
    if (!o || f === null || no || (!has(a, f) && !has(b, f))) return;
    let gone = false;
    const read = (fs: Record<string, FileMeta>, v: number) => (has(fs, f) ? fileText(id, v, f) : Promise.resolve(""));
    void Promise.all([read(b, o.n), read(a, n)]).then(
      ([x, y]) => { if (!gone) diff = { before: x, after: y }; },
      e => { if (!gone) diffFailed = `It could not be compared: ${e instanceof Error ? e.message : String(e)}`; },
    );
    return () => { gone = true; };
  });
  const diffLines = $derived(diff ? lineDiff(diff.before, diff.after) : []);
  const mark = { same: "  ", del: "- ", add: "+ " } as const;
  const openChange = $derived(other && file !== null ? change(file) : null);
  const changeLine = (c: Change, from: number, to: number) =>
    c === "added" ? `Added in v${to}: not in v${from}.` : c === "removed" ? `Removed in v${to}: only v${from} has it.` : c === "same" ? `The same in v${from} and v${to}.` : `From v${from} to v${to}.`;
</script>

<div class="ifiles">
  <div class="itree">
    <label class="iver"><span>Version</span>
      <select value={shown} onchange={e => onVersion(Number(e.currentTarget.value))}>
        {#each rows as r (r.n)}<option value={r.n}>v{r.n}{r.n === current ? " · current" : ""} · {r.who} · {r.when}</option>{/each}
      </select>
    </label>
    {#if versions.length > 1}
      <label class="iver"><span>Compare with</span>
        <select value={other?.n ?? ""} onchange={e => onCompare(e.currentTarget.value === "" ? null : Number(e.currentTarget.value))}>
          <option value="">No other version</option>
          {#each rows as r (r.n)}{#if r.n !== shown}<option value={r.n}>v{r.n}{r.n === current ? " · current" : ""} · {r.who} · {r.when}</option>{/if}{/each}
        </select>
      </label>
    {/if}
    <p class="icount">{fileCount(tree)} {fileCount(tree) === 1 ? "file" : "files"}{#if other}{" "}· from v{other.n} to v{shown}{/if}</p>
    {#snippet branch(nodes: FileNode[])}
      <ul>
        {#each nodes as n (n.path)}
          <li>
            {#if n.kind === "dir"}
              <details open><summary>{shownText(n.name)}/</summary>{@render branch(n.children)}</details>
            {:else}
              {@const c = other ? change(n.path) : "same"}
              <button type="button" class="ifile" data-change={c === "same" || c === "unknown" ? undefined : c} aria-current={n.path === file ? "true" : undefined} title={shownText(n.path)} onclick={() => onFile(n.path)}>
                <span>{shownText(n.name)}</span><small>{#if CHANGE_WORDS[c]}<em>{CHANGE_WORDS[c]}</em>{" "}{/if}{bytesText(n.meta.size)}</small>
              </button>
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
    {:else if other && (has(files, file) || has(before, file))}
      {@const m = meta ?? before[file]}
      <div class="ihead">
        <h3>{shownText(file)}</h3>
        <p data-compare={openChange}>{changeLine(openChange ?? "changed", other.n, shown)} {m.content_type} · {bytesText(m.size)}</p>
      </div>
      {#if unlike}
        <p class="inone">{unlike}</p>
      {:else if diffFailed}
        <p class="ierr" role="alert">{diffFailed}</p>
      {:else if !diff}
        <p class="inone">Loading…</p>
      {:else}
        {#if diff.before === diff.after}<p class="inone">No line changed.</p>{/if}
        <div class="isrc" role="region" aria-label="Changes" tabindex="-1"><pre class="itx idiff">{#each diffLines as l, i (i)}<span class={l.kind}>{mark[l.kind]}{shownText(l.text)}</span>{/each}</pre></div>
      {/if}
    {:else if !meta}
      <p class="inone">v{shown} has no file “{shownText(file)}”.</p>
    {:else}
      <div class="ihead">
        <h3>{shownText(file)}</h3>
        <p>{meta.content_type} · {bytesText(meta.size)}{#if meta.sha256}{" · "}<span class="ihash" title={`sha256:${meta.sha256}`}>sha256:{meta.sha256.slice(0, 12)}</span>{/if}</p>
      </div>
      {#if failed}<p class="ierr" role="alert">{failed}</p>{/if}
      {#if how?.as === "text"}
        {#if text === null && !failed}<p class="inone">Loading…</p>{/if}
        {#if text !== null}
          <div class="isrc" role="region" aria-label="Contents" tabindex="-1"><pre class="iln" aria-hidden="true">{lines.map(l => l.n).join("\n")}</pre><pre class="itx">{lines.map(l => l.text).join("\n")}</pre></div>
        {/if}
      {:else if how?.as === "image"}
        {#if image}<img class="iimg" src={image} alt={shownText(file)} />{:else if !failed}<p class="inone">Loading…</p>{/if}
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
  .iver + .iver { margin-top: 8px; }
  .iver select { width: 100%; min-width: 0; }
  .icount { margin: 8px 0 4px; font-size: 12px; color: var(--muted); }
  .itree ul { list-style: none; margin: 0; padding: 0 0 0 12px; }
  .itree nav > ul { padding-left: 0; }
  .itree summary { cursor: pointer; padding: 3px 4px; font: 500 13px var(--mono); overflow-wrap: anywhere; }
  .ifile { display: flex; width: 100%; justify-content: space-between; gap: 8px; min-height: 0; padding: 3px 6px; border: 0; border-radius: var(--radius-xs); background: none; font: 13px var(--mono); text-align: left; color: var(--fg); overflow-wrap: anywhere; }
  .ifile small { color: var(--muted); font: 11.5px var(--font); white-space: nowrap; }
  .ifile em { font-style: normal; font-weight: 600; }
  .ifile[data-change="added"] em { color: var(--tag-green-fg); }
  .ifile[data-change="removed"] em { color: var(--tag-red-fg); }
  .ifile[data-change="removed"] > span { text-decoration: line-through; color: var(--muted); }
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
  .idiff span { display: block; }
  .idiff .add { background: var(--tag-green-bg); color: var(--tag-green-fg); }
  .idiff .del { background: var(--tag-red-bg); color: var(--tag-red-fg); }
  .iimg { display: block; max-width: 100%; height: auto; border: 1px solid var(--border); border-radius: var(--radius-sm); background: repeating-conic-gradient(var(--hover) 0 25%, transparent 0 50%) 0 0 / 16px 16px; }
  @media (max-width: 700px) { .ifiles { grid-template-columns: minmax(0, 1fr); } .isrc { max-height: none; } }
</style>
