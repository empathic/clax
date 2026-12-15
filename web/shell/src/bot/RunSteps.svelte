<svelte:options css="injected" />

<script lang="ts">
  // A ClaxBot run's steps, as the run panel (RunPanel) and the Inspect page
  // (`inspect/`) show them: its narration, each script as a card (its
  // title, its code, every `clax` call it made with how it went and how
  // long it took, its operation's name opening that operation's
  // documentation under the call, its logs and its output), collapsed except the live one and
  // any that failed, its code formatted and coloured (`code.ts`) unless
  // Raw, one switch for every card, shows it as the script wrote it; its end (Done with its summary and Sources, Gave up,
  // or Stopped with how a failed model call failed). Every string in it is
  // the model's, a script's or a page's: shown as text.
  import { type BotRun, type BotStep, type OpDoc, runOperations } from "./api";
  import { type Run, format } from "./code";
  import { callCost, openByDefault, opFacts, tail, turnActivity, webSource } from "./model";
  import ModelError from "./ModelError.svelte";

  let { run, now, admin = false, empty = null }: {
    run: BotRun | null;
    /** The clock a running turn's activity line counts from. */
    now: number;
    /** Whether the viewer is an admin, who is sent to fix a failed model call on the instance's key. */
    admin?: boolean;
    /** What the list says while it has no step; null says nothing. */
    empty?: string | null;
  } = $props();
  const callsLine = (s: BotStep) => { const c = s.calls ?? []; const ms = c.reduce((n, x) => n + x.ms, 0); return s.status === "running" ? `running · ${c.length} call${c.length === 1 ? "" : "s"}` : `${c.length} call${c.length === 1 ? "" : "s"} · ${ms} ms`; };
  // Whether the scripts' code is shown as written, not formatted.
  let raw = $state(false);
  // Each script's code formatted once: a finished step's code never changes.
  const formatted = new Map<string, Run[]>();
  const runsOf = (code: string) => { let r = formatted.get(code); if (!r) formatted.set(code, r = format(code)); return r; };
  // A call's operation, opened under its row ("<step>.<call>"): its documentation,
  // read for the run on the first one opened (again after a failure).
  let opened = $state<string | null>(null);
  $effect(() => { void run?.id; opened = null; });
  let docs = $state<{ run: string; ops?: Map<string, OpDoc>; failed?: boolean } | null>(null);
  function openOp(k: string) {
    opened = opened === k ? null : k;
    const id = run?.id;
    if (!id || (docs?.run === id && !docs.failed)) return;
    docs = { run: id };
    runOperations(id).then(r => { if (docs?.run === id) docs = { run: id, ops: new Map(r.operations.map(o => [o.op, o])) }; }, () => { if (docs?.run === id) docs = { run: id, failed: true }; });
  }
  const output = (s: BotStep) => (s.value === undefined ? null : typeof s.value === "string" ? s.value : JSON.stringify(s.value, null, 2));
</script>

<ol class="steps rsteps" aria-label="Steps">
  {#each run?.steps ?? [] as s (s.n)}
    <li class={`step ${s.kind}`}>
      {#if s.kind === "turn"}
        {#if s.status === "running" && s.thinking}<p class="think" aria-label="Its reasoning so far">{tail(s.thinking, 600)}</p>{/if}
        {#if s.text}<p class="who">ClaxBot</p><p class="say">{s.text}</p>{/if}
        {#if s.status === "running"}<p class="say muted activity"><span class="pulse" aria-hidden="true"></span>{turnActivity(s, now)}</p>{/if}
      {:else if s.kind === "script"}
        <details open={openByDefault(s) || !!s.error}>
          <summary><span class="t">{s.title ?? "Script"}</span><span class="meta">{callsLine(s)}</span>{#if s.error}<span class="bad">failed</span>{/if}</summary>
          {#if s.code}
            <p class="codeh"><span>Code</span><button type="button" class="ghost" aria-pressed={raw} onclick={() => { raw = !raw; }}>Raw</button></p>
            <pre class="code" aria-label="Code"><code>{#if raw}{s.code}{:else}{#each runsOf(s.code) as r, i (i)}{#if r.k}<span class={r.k}>{r.t}</span>{:else}{r.t}{/if}{/each}{/if}</code></pre>
          {/if}
          {#if s.calls?.length}
            <ul class="calls" aria-label="Calls">
              {#each s.calls as c, i (i)}{@const k = `${s.n}.${i}`}{@const d = docs?.ops?.get(c.op)}<li class:bad={!c.ok}><span aria-label={c.ok ? "ok" : "failed"}>{c.ok ? "✓" : "✗"}</span> <button type="button" class="op" aria-expanded={opened === k} onclick={() => openOp(k)}><code>{c.op}</code></button>{#if c.web?.query ?? c.web?.url ?? c.target}{" "}<span class="tg">{c.web?.query ?? c.web?.url ?? c.target}</span>{/if}{#if webSource(c.web?.source)}{" "}<span class="src">{webSource(c.web?.source)}</span>{/if}{#if callCost(c.cost_milli)}{" "}<span class="cc">{callCost(c.cost_milli)}</span>{/if}<span class="ms">{c.ms} ms</span>{#if c.error}<span class="ce">{c.error}</span>{/if}{#if opened === k}<div class="opdoc">{#if docs?.failed}<p class="err">Could not load its documentation.</p>{:else if !docs?.ops}<p>Loading…</p>{:else if d}<code>{d.signature}</code><p>{d.doc}</p><p class="facts">{opFacts(d)}</p>{:else}<p>No documentation for this operation.</p>{/if}</div>{/if}</li>{/each}
            </ul>
          {/if}
          {#if s.logs?.length}<pre class="out" aria-label="Logs">{s.logs.join("\n")}</pre>{/if}
          {#if output(s) !== null}<pre class="out" aria-label="Output">{output(s)}</pre>{/if}
          {#if s.error}<p class="err">{s.error}</p>{/if}
        </details>
      {:else if s.kind === "finish"}
        <p class="who">Done</p>{#if s.summary}<p class="say">{s.summary}</p>{/if}
        {#if s.sources?.length}
          <ul class="sources" aria-label="Sources">
            {#each s.sources.filter(x => /^https?:\/\//i.test(x.url)) as x, i (i)}<li><a href={x.url} target="_blank" rel="noopener noreferrer">{x.title || x.url}</a></li>{/each}
          </ul>
        {/if}
      {:else if s.kind === "give_up"}
        <p class="who">Gave up</p>{#if s.reason}<p class="say">{s.reason}</p>{/if}
      {:else}
        <!-- The header says why in words; a stop code is never shown as it is. -->
        <p class="who">Stopped</p>{#if s.instance_problem}<ModelError problem={s.instance_problem} run={run?.id ?? ""} />{:else if s.error_detail}<ModelError detail={s.error_detail} {admin} keySource={run?.key_source} />{/if}
      {/if}
    </li>
  {:else}
    {#if empty}<li class="step"><p class="say muted">{empty}</p></li>{/if}
  {/each}
</ol>

<style>
  :global {
    .rsteps { list-style: none; margin: 0; padding: 0; display: grid; gap: 10px; font-size: 13.5px; }
    .rsteps .who { margin: 0; font: 600 12px var(--font); color: var(--agent-ink); }
    .rsteps .say { margin: 2px 0 0; line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; }
    .rsteps .muted { color: var(--muted); }
    .rsteps .think { margin: 0 0 4px; padding-left: 8px; border-left: 2px solid var(--border); font-size: 12.5px; font-style: italic; line-height: 1.5; color: var(--muted); white-space: pre-wrap; overflow-wrap: anywhere; }
    .rsteps .activity { display: flex; align-items: center; gap: 6px; font-variant-numeric: tabular-nums; }
    .rsteps .pulse { flex: none; width: 6px; height: 6px; border-radius: 50%; background: var(--agent); animation: rsteps-pulse 1.2s ease-in-out infinite; }
    @keyframes rsteps-pulse { 50% { opacity: .25; } }
    @media (prefers-reduced-motion: reduce) { .rsteps .pulse { animation: none; } }
    .rsteps details { border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--card); }
    .rsteps summary { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 8px; padding: 8px 10px; cursor: pointer; }
    .rsteps summary .t { font-weight: 600; overflow-wrap: anywhere; min-width: 0; }
    .rsteps summary .meta { font-size: 12px; color: var(--muted); margin-left: auto; }
    .rsteps .bad { color: var(--danger); }
    .rsteps summary .bad { font-size: 12px; font-weight: 600; }
    .rsteps pre { margin: 0 10px 8px; font: 12px/1.5 var(--mono); background: var(--hover); border: 1px solid var(--border); border-radius: var(--radius-xs); padding: 6px 8px; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 260px; overflow: auto; }
    .rsteps .codeh { display: flex; align-items: center; justify-content: space-between; margin: 0 10px 4px; font-size: 12px; color: var(--muted); }
    .rsteps .codeh button { min-height: 24px; padding: 2px 8px; font-size: 12px; color: var(--muted); border-color: var(--border); }
    .rsteps .codeh button[aria-pressed="true"] { background: var(--hover); color: var(--fg); border-color: var(--border-hover); }
    .rsteps .code .kw { color: var(--tag-purple-fg); }
    .rsteps .code .str { color: var(--tag-green-fg); }
    .rsteps .code .num { color: var(--tag-blue-fg); }
    .rsteps .code .com { color: var(--muted); font-style: italic; }
    .rsteps .calls { list-style: none; margin: 0 10px 8px; padding: 0; display: grid; gap: 2px; font-size: 12.5px; }
    .rsteps .calls li { display: flex; flex-wrap: wrap; gap: 0 6px; align-items: baseline; }
    .rsteps .calls li > span:first-child { color: var(--agent-ink); }
    .rsteps .calls li.bad > span:first-child { color: var(--danger); }
    .rsteps .calls code { font: 12px var(--mono); }
    .rsteps .calls .tg { color: var(--muted); overflow-wrap: anywhere; min-width: 0; }
    .rsteps .calls .src, .rsteps .calls .cc { color: var(--muted); font-size: 12px; }
    .rsteps .calls .ms { margin-left: auto; color: var(--muted); font-variant-numeric: tabular-nums; }
    .rsteps .calls .ce { flex-basis: 100%; color: var(--danger); }
    .rsteps .calls .op { min-height: 0; padding: 0 2px; margin: 0 -2px; font: inherit; color: inherit; background: none; border-color: transparent; border-radius: var(--radius-xs); }
    .rsteps .calls .op code { text-decoration: underline dotted var(--muted); text-underline-offset: 3px; }
    .rsteps .calls .opdoc { flex-basis: 100%; margin: 2px 0 6px 16px; padding: 6px 8px; border-left: 2px solid var(--border); background: var(--hover); border-radius: var(--radius-xs); min-width: 0; }
    .rsteps .calls .opdoc code { display: block; white-space: pre-wrap; overflow-wrap: anywhere; color: var(--agent-ink); }
    .rsteps .calls .opdoc p { margin: 4px 0 0; line-height: 1.45; overflow-wrap: anywhere; }
    .rsteps .calls .opdoc .facts { color: var(--muted); font-size: 12px; }
    @media (max-width: 700px) { .rsteps .calls .op { min-height: 28px; } }
    .rsteps .sources { margin: 4px 0 0; padding-left: 18px; font-size: 12.5px; overflow-wrap: anywhere; }
    .rsteps .sources a { color: var(--accent-ink); text-decoration: underline; }
    .rsteps .err { margin: 0; color: var(--danger); font-size: 12.5px; }
    .rsteps details .err { margin: 0 10px 8px; }
    .rsteps .merr { font-size: 13px; }
    .rsteps .merr-next a { font-weight: 600; }
  }
</style>
