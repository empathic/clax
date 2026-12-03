<svelte:options css="injected" />

<script lang="ts">
  // The Inspect page's Declares: the capabilities the current version
  // declares, each in force or waiting for approval (as the Permissions
  // panel reads them, `GET …/permissions`), and its packs
  // (`GET …/packs`): each pack the current version carries, and each older
  // version's pack that an unended ClaxBot run started with and still uses
  // until it ends. A pack is part of the clax's source and asks nobody for
  // anything. Of each: its name, its short hash, the version that carries
  // it, whether it is current or how many running runs still use it, and
  // its files (each a link to Files at that version); of a current pack
  // also what its cases did on this build and, when new runs leave it out,
  // why, what its library reaches, its operations, its agents (model tier,
  // what each may call, its limits against this Clax's, who last wrote its
  // words, a ClaxBot run said apart from a person, and its words), its
  // skills and the packs it calls. Each route answers whoever may read it;
  // to anyone else it answers a refusal and its part shows nothing.
  // Read-only. Everything a pack's files say is its author's text, shown
  // as text, never rendered.
  import { shortHash, shownText } from "../caps/shown-text";
  import { packs, permissions } from "./api";
  import { capabilityLines } from "./model";
  import { accessWords, bindWords, dependsOnLines, fileOrder, limitWords, needsLines, packAgents, packSkills, refusedWords, testWords, useWords, wordsByOf, wordsByWords } from "./packs";

  let { id, onOpen }: { id: string; onOpen(version: number, path: string): void } = $props();
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let perms = $state<Awaited<ReturnType<typeof permissions>>>(null);
  let pv = $state<Awaited<ReturnType<typeof packs>>>(null);
  $effect(() => {
    let gone = false;
    void Promise.all([permissions(id), packs(id)]).then(([p, k]) => { if (gone) return; perms = p; pv = k; loaded = true; }, e => { if (!gone) { error = `This part could not load: ${e instanceof Error ? e.message : String(e)}`; loaded = true; } });
    return () => { gone = true; };
  });
  const caps = $derived(perms ? capabilityLines(perms) : []);
  const list = $derived(pv?.packs ?? []);
  /** A plain click opens the file within the page; any other keeps the link's own behavior. */
  const open = (e: MouseEvent, n: number, path: string) => {
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    onOpen(n, path);
  };
  const href = (n: number, path: string) => `?${new URLSearchParams({ v: String(n), file: path })}`;
</script>

{#if !loaded}
  <p class="inone">Loading…</p>
{:else if error}
  <p class="ierr" role="alert">{error}</p>
{:else if !caps.length && !list.length}
  <p class="inone">Nothing to show here.</p>
{:else}
  {#if caps.length}
    <h3>Capabilities</h3>
    <ul class="ilist" aria-label="Capabilities">
      {#each caps as c (c.name)}<li><code>{c.name}</code><span>{c.state}</span></li>{/each}
    </ul>
  {/if}
  {#if list.length}
    <h3>Packs</h3>
    <ul class="ipacks" aria-label="Packs">
      {#each list as p (`${p.name}@${p.hash}`)}
        {@const files = p.files ?? {}}
        {@const agents = packAgents(files)}
        {@const skills = packSkills(files)}
        {@const tests = testWords(p.tests)}
        {@const binds = bindWords(p.tests)}
        <li data-pack={p.name} data-current={p.current ? "" : undefined}>
          <p class="ipn">
            <strong>{shownText(p.name)}</strong>
            <code title={p.hash}>{shortHash(p.hash)}</code>
            <span class="imuted">v{p.version}</span>
            <span class="ist" data-use>{useWords(p)}</span>
          </p>
          {#if tests}<p class="imuted" data-tests={p.tests?.status ?? "none"}>{tests}</p>{/if}
          {#if binds}<p class="ibind" data-binds={p.tests?.why ?? ""}>{binds}</p>{/if}

          {#if p.current}
            <h4>What its library reaches</h4>
            <ul class="iplain" aria-label="Needs">{#each needsLines(p.needs) as l, i (i)}<li>{shownText(l)}</li>{/each}</ul>

            <h4>Operations</h4>
            <ul class="iplain" aria-label="Operations">
              {#each p.operations ?? [] as op (op.name)}
                <li data-op={op.name}><code>{shownText(op.name)}</code> <span class="imuted">{accessWords(op)}</span></li>
              {:else}
                <li class="imuted">It declares no operation.</li>
              {/each}
            </ul>

            {#if p.depends_on?.length}
              <h4>Packs it calls</h4>
              <ul class="iplain" aria-label="Packs it calls">{#each dependsOnLines(p.depends_on) as l, i (i)}<li data-dep>{shownText(l)}</li>{/each}</ul>
            {/if}
          {/if}

          {#if agents.length}
            <h4>Agents</h4>
            {#each agents as a (a.name)}
              <div class="iagent" data-agent={a.name}>
                <p><strong>{shownText(a.name)}</strong> <span class="imuted">{a.model === null ? "tier not known" : `${shownText(a.model)} tier`}; may call {a.allow.length ? shownText(a.allow.join(", ")) : "nothing"}</span></p>
                {#if a.model !== null}<p class="imuted" data-limits>{limitWords(a.limits)}</p>{/if}
                {#if a.start !== null}<p class="imuted" data-start>{a.start === "owner" ? "Started only by whoever answers for this clax" : `Started by anyone at level ${shownText(a.start)} or above`}</p>{/if}
                {#if p.current}{#each refusedWords(a, pv?.environment) as r, i (i)}<p class="irefused" data-refused>{shownText(r)}</p>{/each}{/if}
                {#if p.current}
                  {@const wb = wordsByOf(p, a.name)}
                  {@const said = wordsByWords(wb)}
                  {#if said}<p class={wb?.kind === "claxbot" ? "ibind" : "imuted"} data-words-by={wb?.kind}>{shownText(said)}</p>{/if}
                {/if}
                {#if a.words !== null}
                  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                  <pre class="itext" tabindex="0" aria-label={`${a.name}'s words`}>{shownText(a.words)}</pre>
                {/if}
              </div>
            {/each}
          {/if}

          {#if skills.length}
            <h4>Skills</h4>
            {#each skills as s (s.name)}
              <div class="iagent" data-skill={s.name}>
                <p><strong>{shownText(s.name)}</strong>{#if s.description !== null}{" "}<span class="imuted">{shownText(s.description)}</span>{/if}</p>
                {#if s.about.length}<p class="imuted">About {shownText(s.about.join(", "))}</p>{/if}
                {#if s.text !== null}
                  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                  <pre class="itext" tabindex="0" aria-label={`The skill ${s.name}'s text`}>{shownText(s.text)}</pre>
                {/if}
              </div>
            {/each}
          {/if}

          <h4>Files</h4>
          {#if Object.keys(files).length}
            {#each fileOrder(Object.keys(files)) as path (path)}
              {@const full = `packs/${p.name}/${path}`}
              <details class="ifilebox" data-file={path}>
                <summary><code>{shownText(path)}</code></summary>
                <p><a href={href(p.version, full)} onclick={e => open(e, p.version, full)}>Open in Files at v{p.version}</a></p>
                <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
                <pre class="itext" tabindex="0" aria-label={path}>{shownText(files[path])}</pre>
              </details>
            {/each}
          {:else}
            <p class="imuted"><a href={href(p.version, `packs/${p.name}/pack.json`)} onclick={e => open(e, p.version, `packs/${p.name}/pack.json`)}>Open in Files at v{p.version}</a></p>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  .ilist { list-style: none; margin: 0; padding: 0; border-top: 1px solid var(--border); }
  .ilist li { display: flex; flex-wrap: wrap; justify-content: space-between; gap: 4px 16px; padding: 8px 4px; border-bottom: 1px solid var(--border); font-size: 13.5px; }
  .ilist li > span:last-child { color: var(--muted); }
  .ilist code { font: 13px var(--mono); }
  .ipacks { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; }
  .ipacks > li { min-width: 0; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); padding: 10px 12px; font-size: 13.5px; }
  .ipacks p { margin: 4px 0 0; overflow-wrap: anywhere; }
  .ipacks h4 { margin: 14px 0 4px; font-size: 13px; font-weight: 600; }
  .ipn { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; margin: 0 !important; }
  .ipn code { font: 12.5px var(--mono); color: var(--muted); }
  .ist { margin-left: auto; font-weight: 600; font-size: 12.5px; }
  .imuted { color: var(--muted); font-size: 12.5px; }
  .ibind, .irefused { color: var(--danger); font-size: 12.5px; }
  .iplain { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .iplain li { overflow-wrap: anywhere; }
  .iplain code, .ifilebox code { font: 12.5px var(--mono); overflow-wrap: anywhere; }
  .iagent { margin: 6px 0 0; min-width: 0; }
  .ifilebox { margin: 4px 0 0; min-width: 0; }
  .ifilebox summary { cursor: pointer; padding: 2px 0; }
  .ifilebox a { color: var(--accent-ink); text-decoration: underline; font-size: 12.5px; }
  .itext { margin: 4px 0 0; max-height: 240px; overflow: auto; background: var(--bg); border: 1px solid var(--border); border-radius: var(--radius-sm); padding: 8px 10px; font: 12px/1.45 var(--mono); white-space: pre-wrap; overflow-wrap: anywhere; }
  .itext:focus-visible { outline: 2px solid var(--focus); outline-offset: 1px; }
</style>
