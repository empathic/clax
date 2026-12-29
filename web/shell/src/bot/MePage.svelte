<svelte:options css="injected" />

<script lang="ts">
  // Settings, Your ClaxBot (spec 2026-10-21-claxbot D11, §7, §11.7), in two
  // tabs. Usage (the default): where this person's credits stand, in a
  // sentence; buying more, where the instance sells them; the week's meter;
  // the bought credits; and what used them, by cost line and by run, each
  // run linking to its artifact with its run panel open. Key and web
  // (`?tab=key`, or an address naming one of its headings): the model key
  // their runs use (their own Anthropic key, set, replaced or removed here,
  // write-only, and the switch to use it; off, the instance's; under it,
  // its last failed request and what the provider said, until one goes
  // through or the key is set again), and whether ClaxBot may use the web
  // for them. Shown to anyone the daemon answers `GET /api/me/bot` for;
  // elsewhere it says ClaxBot is not on this Clax.
  import { onMount } from "svelte";
  import { refusal } from "../people/refusal";
  import { type MeBot, type MeUsage, clearOwnKey, meUsage, setOwnKey, setWebChoice, useOwnKey } from "./api";
  import { refresh } from "./me";
  import { relativeTime } from "../format";
  import { BASE_UNITS, ORDER_OF_USE, UNITS, buyLink, credits, meter, resetDay, runStatus, tokens, usageState } from "./model";
  import BotPage from "./BotPage.svelte";
  import KeyField from "./KeyField.svelte";
  import Meter from "./Meter.svelte";
  import ModelError from "./ModelError.svelte";
  import Switch from "./Switch.svelte";
  import { holdReveal } from "../settings/first-data";

  let { now }: { now?: () => Date } = $props();
  let me = $state<MeBot | null>(null);
  let none = $state(false);
  let usage = $state<MeUsage | null>(null);
  let err = $state<string | null>(null);
  let busy = $state(false);
  // Shown in Settings, the screen waits for the person's ClaxBot and their week's use.
  const bot = holdReveal();
  const used = holdReveal();
  const WHY: Record<string, string> = { admin_off: "Off on this instance", not_configured: "Not configured" };
  const web = $derived(me?.web ?? null);
  const instanceWhy = $derived(web?.why_off && web.why_off !== "person_off" ? WHY[web.why_off] ?? null : null);
  // Which operations are offered: both while web use is off on this instance, as the switch then shows what it would turn on.
  const ops = $derived(web?.offered ? web.operations : { search: true, fetch: true });
  // What a request of each offered operation costs them, per thousand as the Pricing page words it (the daemon sends one request's milli-credits).
  const cost = $derived.by(() => {
    const p = web?.prices;
    const search = ops.search && p?.search_milli != null ? p.search_milli : null;
    const fetch = ops.fetch && p?.fetch_milli != null ? p.fetch_milli : null;
    const parts = [search != null ? `Searches cost ${credits(search * 1000)} credits` : null, fetch != null ? `${search != null ? "reading" : "Reading"} a page ${credits(fetch * 1000)} credits` : null].filter(Boolean);
    return parts.length ? `${parts.join(" and ")}, per ${UNITS.kreq}.` : "";
  });
  const what = $derived(ops.search && ops.fetch ? "search the web and read pages" : ops.search ? "search the web" : "read web pages");
  const m = $derived(me ? meter(me.week) : null);
  const at = (iso: string) => new Date(iso).toLocaleString("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  const take = (x: MeBot | null) => { if (x) me = x; else none = true; };
  async function change(fn: () => Promise<MeBot>) {
    busy = true; err = null;
    try { await fn(); take(await refresh()); } catch (e) { err = refusal(e); } finally { busy = false; }
  }
  const pack = $derived(me?.purchase?.available ? me.purchase : null);
  const bought = $derived(me?.week.purchased_milli ?? 0);
  const TABS = [{ id: "usage", label: "Usage", href: "/settings/claxbot" }, { id: "key", label: "Key and web", href: "/settings/claxbot?tab=key" }];
  // Settings mounts the page afresh for another query, so the tab is the one it opened at.
  const tab = new URLSearchParams(location.search).get("tab") === "key" || /^#me-(k|web)$/.test(location.hash) ? "key" : "usage";
  onMount(() => {
    document.title = "Your ClaxBot · Settings · Clax";
    void refresh().then(take, e => { err = refusal(e); }).finally(bot);
    void meUsage().then(u => { usage = u; }, () => {}).finally(used);
  });
</script>

<BotPage title="Your ClaxBot" tabs={TABS} current={tab}>
  {#if err}<p class="err" role="alert">{err}</p>{/if}
  {#if none}
    <p class="note">ClaxBot is not on this Clax.</p>
  {:else if me && m && tab === "usage"}
    <p class="me-state">{usageState(me)}</p>
    {#if pack}<p class="me-buy-p"><a class="buy" href="/settings/buy">{buyLink(pack)}</a></p>{/if}
    <section class="bcard" aria-labelledby="me-w">
      <h3 id="me-w">This week</h3>
      <div class="mew">
        {#if m.total}
          <b>{credits(m.spent)} <span class="note">of {credits(m.total)} credits</span></b>
          <Meter {m} label="Your credits this week" />
          <span class="note">Resets {resetDay(me.week.end)}{me.week.lift_milli ? ` · includes a lift of ${credits(me.week.lift_milli)}` : ""}{me.unenforced ? " · not enforced" : ""}</span>
        {:else}
          <span class="note">No weekly credits.</span>
        {/if}
      </div>
    </section>
    {#if pack || bought > 0}
      <section class="bcard" aria-labelledby="me-buy">
        <h3 id="me-buy">Bought credits</h3>
        <p>{`You have ${bought ? credits(bought) : "no"} bought credits${bought ? " left" : ""}.${me.week.purchased_spent_milli ? ` ${credits(me.week.purchased_spent_milli)} were used this week.` : ""}`}</p>
        <p>{ORDER_OF_USE}</p>
      </section>
    {/if}
    <section class="bcard" aria-labelledby="me-r">
      <h3 id="me-r">What used it</h3>
      {#if usage?.totals.length}
        <ul class="stats me-lines">
          {#each usage.totals as t (t.line)}<li class="stat"><b>{credits(t.credits_milli)} credits</b><span>{t.label ?? t.line} · {t.qty.toLocaleString("en-US")} {t.unit ? BASE_UNITS[t.unit as keyof typeof BASE_UNITS] ?? t.unit : ""}</span></li>{/each}
        </ul>
      {/if}
      <div class="scroll">
        <table class="mer">
          <caption>This week's runs</caption>
          <thead><tr><th>Run</th><th>Artifact</th><th>Status</th><th class="num">Scripts</th><th class="num">Compute</th><th class="num">Tokens</th><th>Key</th><th class="num">Credits</th></tr></thead>
          <tbody>
            {#each usage?.runs ?? [] as r (r.id)}
              <tr>
                <td>{at(r.started_at)}</td>
                <td>{#if r.artifact_id}<a href={`/a/${encodeURIComponent(r.artifact_id)}#run=${encodeURIComponent(r.id)}`}>{r.artifact_title ?? r.artifact_id}</a>{:else}—{/if}</td>
                <td>{runStatus({ status: r.status })}</td>
                <td class="num">{r.scripts}</td>
                <td class="num">{(r.cpu_gb_s ?? 0).toLocaleString("en-US", { maximumFractionDigits: 1 })} CPU·GB-s</td>
                <td class="num">{tokens(r.tokens)}</td>
                <td>{r.key_source === "own" ? "Yours" : "Instance"}</td>
                <td class="num">{credits(r.credits_milli)}</td>
              </tr>
            {:else}<tr><td colspan="8" class="note">{usage ? "No runs this week." : "Loading…"}</td></tr>{/each}
          </tbody>
        </table>
      </div>
      <p class="note"><a href="/settings/audit?actor=claxbot">Everything ClaxBot did for you</a>, in the audit log.</p>
    </section>
  {:else if me}
    <section class="bcard" aria-labelledby="me-k">
      <h3 id="me-k">Model key</h3>
      <p>Your own Anthropic key pays for your tokens; script compute still spends credits. Off, ClaxBot uses the instance's key and tokens spend credits too.</p>
      <div class="mek">
        <Switch checked={me.key.use_own} label="Use my own Anthropic key" disabled={!me.key.own?.set} busy={busy} describedby="me-k-why" onchange={on => change(() => useOwnKey(on))} />
        {#if !me.key.own?.set}<small id="me-k-why" class="note">Set a key first.</small>{/if}
        {#if me.key.own?.problem}<p class="note mek-problem" role="alert">{me.key.own.problem}</p>{/if}
        <KeyField info={me.key.own} label="Your Anthropic key" clearLabel="Remove" {now} onSave={k => change(() => setOwnKey(k))} onClear={() => change(clearOwnKey)} />
        {#if me.key.own?.last_problem}<div class="mek-last"><ModelError detail={me.key.own.last_problem} keySource="own" before={`The last request with this key failed ${relativeTime(me.key.own.last_problem.at, now?.() ?? new Date())}:`} next={false} /></div>{/if}
        <small class="note mek-host">Stored encrypted; ClaxBot sends it only to {#if me.provider_host}<b>{me.provider_host}</b>, the provider a key set now is bound to{:else}the provider's configured address{/if}.</small>
      </div>
    </section>
    {#if web}
      <section class="bcard" aria-labelledby="me-web">
        <h3 id="me-web">Web</h3>
        <div class="mek mew-web">
          <Switch checked={web.why_off === null} label={`Let ClaxBot ${ops.search && ops.fetch ? "search and read the web" : what}`} disabled={!!instanceWhy} busy={busy} describedby="me-web-why" onchange={on => change(() => setWebChoice(on))} />
          <small id="me-web-why" class="note">{instanceWhy ? `${instanceWhy}.` : `ClaxBot may ${what} for you; ${ops.search && ops.fetch ? "what a run searches for and the pages it reads" : ops.search ? "what a run searches for" : "the pages a run reads"} can carry data out.`}{#if cost}{` ${cost}`}{/if}</small>
        </div>
      </section>
    {/if}
  {:else if !err}
    <p class="note" role="status">Loading…</p>
  {/if}
</BotPage>

<style>
  :global {
    .bpg .me-state { margin: 0; font-size: 15px; line-height: 1.5; max-width: 72ch; }
    .bpg .me-buy-p { margin: 0; }
    .bpg .me-buy-p a { text-decoration: underline; text-underline-offset: 2px; font-weight: 600; }
    .bpg .me-lines { list-style: none; margin: 0 0 12px; padding: 0; }
    .bpg .mer caption { text-align: start; font-size: 12.5px; font-weight: 600; color: var(--muted); padding: 0 8px 6px; }
    .mew { display: grid; gap: 6px; max-width: 520px; margin-bottom: 12px; }
    .mew b { font-size: 20px; font-variant-numeric: tabular-nums; }
    .mek { display: grid; gap: 10px; max-width: 560px; }
    .mek-last { font-size: 13px; padding: 8px 10px; border-radius: var(--radius-sm); border: 1px solid var(--border); background: var(--card); min-width: 0; }
    .mek-last .merr-lead { color: var(--danger); }
    .mer { min-width: 640px; }
    .bpg .mer a { text-decoration: underline; text-underline-offset: 2px; }
  }
</style>
