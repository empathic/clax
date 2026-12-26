<svelte:options css="injected" />

<script lang="ts">
  // ClaxBot in the artifact view's top bar (spec 2026-10-21-claxbot §11.2–4),
  // loaded with the roster after the first paint (`Who.svelte`), and only
  // where ClaxBot is on for this browser or the address names a run. It
  // lists ClaxBot to the Send menu (`botView`): as the artifact's agents list
  // it (`builtin`), else as this person's ClaxBot says. It shows a ClaxBot
  // button while the artifact has runs (marked while one is active) that
  // opens the run panel (hidden 900 px wide and narrower, where the more
  // menu's ClaxBot item stands in: `setBotOpener`); it gives the more menu its Usage item, the week's
  // meter (marked "your key" on the person's own model key: `meterWords`),
  // and, from 80 % of the week's credits, shows the usage banner over the
  // top of the viewer, under the top bar: it takes no room, so it moves
  // nothing whenever it comes, and Dismiss hides it in this tab until the
  // week ends. The runs the page knows as it starts (the bootstrap block's,
  // or asked beside the view's data: `view/deciders.svelte.ts`) are its
  // first list, so its button shows with the bar. The panel opens by
  // itself on a run this browser starts, and on `#run=<ID>` (or `#run`, the
  // newest active run) in the address, which the New dialog and the audit
  // log link with; a run the artifact's list does not hold is read on its
  // own, once. Each finished step reads this person's ClaxBot again, so the
  // meter moves.
  import { fromStore } from "svelte/store";
  import { mount, onMount, unmount, untrack } from "svelte";
  import type { ArtifactController } from "../view/artifact-controller";
  import { nav } from "../nav";
  import { type BotRun, type RunEvent, type RunSummary, getRun, listRuns } from "./api";
  import { myBot, refresh, seedBot } from "./me";
  import { credits, ended, meter, meterWords } from "./model";
  import { botView } from "./send.svelte";
  import RunPanel from "./RunPanel.svelte";
  import UsageBanner from "./UsageBanner.svelte";
  import { setBotOpener, setUsage } from "../ui/more-menu.svelte";
  import { late } from "../ui/topbar-gate.svelte";
  import { blockRuns, botKnown, runsKnown } from "../view/deciders.svelte";

  let { ctl }: { ctl: ArtifactController } = $props();
  // The bootstrap block's answer, so the meter shows with the bar, and
  // `myBot` below asks nothing, also where this chunk came before the one
  // the page seeds it through (`startDeciders`).
  const known = botKnown();
  if (known !== undefined) seedBot(known);
  if (known && !botView.me) botView.me = known;
  // svelte-ignore state_referenced_locally
  const view = fromStore(ctl.state);
  const sorted = (l: RunSummary[]) => [...l].sort((a, b) => b.started_at.localeCompare(a.started_at));
  let runs = $state<RunSummary[]>(sorted(runsKnown() ?? []));
  const active = $derived(runs.some(r => !ended(r)));
  const week = $derived(botView.me?.enabled ? meter(botView.me.week) : null);
  const weekWords = $derived(botView.me?.enabled ? meterWords(botView.me) : null);
  const shown = $derived(runs.length > 0 || botView.started.length > 0);
  // The bar's ClaxBot button opens the newest active run's panel (else the
  // newest run's), or closes the panel; at phone width, where the button is
  // hidden, the more menu's ClaxBot item does the same.
  const toggleRuns = () => { if (botView.run) botView.close(); else { const id = (runs.find(r => !ended(r)) ?? runs[0])?.id ?? botView.started[0]; if (id) botView.open(id); } };
  $effect(() => {
    setBotOpener(shown ? { label: active ? "ClaxBot, working" : "ClaxBot runs", open: toggleRuns } : null);
    return () => setBotOpener(null);
  });
  // The more menu's Usage item follows the week's meter.
  $effect(() => {
    setUsage(week && weekWords ? { href: "/settings/claxbot", text: `${weekWords.own ? "your key · " : ""}${credits(week.spent)} / ${credits(week.total)}`, label: weekWords.label, title: weekWords.title, warn: week.warn, out: week.exhausted } : null);
    return () => setUsage(null);
  });
  // The first lines of the threads a run answers, as the view holds them.
  const quotes = (ids: string[]) => ids.flatMap(id => {
    const t = view.current.threads.find(x => x.id === id);
    const body = t?.comments?.[0]?.body;
    return body ? [{ id, text: body.split("\n")[0].slice(0, 120) }] : [];
  });
  const onThread = (id: string) => { const t = view.current.threads.find(x => x.id === id); if (t) ctl.selectThread(t); };
  // Whether a run acts for this viewer, who may stop it; anyone else's is read-only.
  const mine = (r: BotRun) => {
    const me = view.current.me;
    const who = r.acting_for?.id;
    return !who || botView.started.includes(r.id) || (!!me && (who === me.public_id || (me.owner === true && who === "*owner")));
  };
  // A run this viewer follows that finished: once its version is out, the
  // view loads it (with the panel open on the run), instead of leaving the
  // placeholder or the version shown up with a Reload chip.
  let landing = $state<string | null>(null);
  const onStep = (ev: RunEvent, r: BotRun) => {
    void refresh().then(b => { if (b) botView.me = b; });
    if (ev.event === "run_end" && r.status === "finished" && mine(r)) landing = r.id;
  };
  $effect(() => {
    const s = view.current;
    if (landing && s.newer && !s.deleted) {
      const id = landing;
      landing = null;
      nav.reload(`${ctl.here(null)}#run=${encodeURIComponent(id)}`);
    }
  });
  const panel = $state({ aid: "", runs: [] as RunSummary[], quotes, onThread, onStep, mine });
  $effect(() => { panel.runs = runs; });
  const load = () => listRuns(ctl.id).then(r => { runs = sorted(Array.isArray(r?.runs) ? r.runs : []); return runs; }, () => runs);
  // The run shown changed state: read the list again.
  let seen = botView.changes;
  $effect(() => { const n = botView.changes; if (n !== seen) { seen = n; untrack(() => { void load(); }); } });
  // A run shown that the list does not hold (just started, another
  // artifact's, one the list leaves out): read on its own, once per ID.
  const tried = new Set<string>();
  $effect(() => {
    const id = botView.run;
    if (!id || tried.has(id) || untrack(() => runs.some(r => r.id === id))) return;
    tried.add(id);
    void getRun(id).then(r => { const { steps: _steps, ...summary } = r; if (!runs.some(x => x.id === id)) runs = sorted([...runs, summary]); }, () => {});
  });
  // ClaxBot as the Send menu lists it: from the artifact's agents when they hold it.
  $effect(() => {
    const listed = view.current.agents.find(a => a.builtin);
    const me = botView.me;
    untrack(() => {
      if (listed) botView.list(ctl.id, listed.live, listed.unavailable ?? null, me);
      else if (me?.enabled) botView.list(ctl.id, me.available, me.unavailable_reason ?? null, me);
    });
  });

  // A dismissed banner stays hidden in this tab until the week it is about ends.
  const DISMISSED = "clax.bot-banner";
  const dismissed = (me: { week?: { end?: string } }) => { try { return sessionStorage.getItem(DISMISSED) === (me.week?.end ?? ""); } catch { return false; } };
  const dismiss = (me: { week?: { end?: string } }) => { try { sessionStorage.setItem(DISMISSED, me.week?.end ?? ""); } catch { /* this page only */ } };

  onMount(() => {
    const aid = ctl.id;
    panel.aid = aid;
    botView.run = null;
    botView.started = [];
    const asked = /^#run(?:=(.+))?$/.exec(location.hash);
    let banner: Record<string, unknown> | null = null;
    let bannerAt: HTMLElement | null = null;
    void myBot().then(me => {
      botView.me = me;
      if (!me?.enabled && !asked && !view.current.agents.some(a => a.builtin)) return;
      // The usage banner over the viewer's top, from 80 % of the week's
      // credits, unless dismissed in this tab for this week.
      const viewer = document.querySelector(".page > .viewer");
      if (me?.enabled && viewer && !dismissed(me)) {
        bannerAt = document.createElement("div");
        bannerAt.className = "bot-banner-at";
        viewer.prepend(bannerAt);
        banner = mount(UsageBanner, { target: bannerAt, props: { me, onDismiss: () => { dismiss(me); if (banner) void unmount(banner); banner = null; bannerAt?.remove(); } } });
      }
      // The runs the bootstrap block holds are this moment's: only a daemon
      // that sent none is asked again.
      void (blockRuns() ? Promise.resolve(runs) : load()).then(list => {
        if (!asked) return;
        const id = asked[1] ? decodeURIComponent(asked[1]) : (list.find(r => !ended(r)) ?? list[0])?.id;
        if (id) botView.open(id);
      });
    });
    const target = document.createElement("div");
    document.body.append(target);
    const v = mount(RunPanel, { target, props: panel });
    return () => {
      void unmount(v); target.remove();
      if (banner) void unmount(banner);
      bannerAt?.remove();
      botView.agent = null; botView.run = null;
    };
  });
</script>

<!-- In a slot of the top bar's (`ui/topbar-gate.svelte.ts`): where it
     comes after the bar has shown, it takes the bar's free end. -->
<span class="slot" use:late>{#if shown}
  <button type="button" class="botbtn hide-sm hide-nr" class:on={active} aria-expanded={!!botView.run} aria-controls="bot-run-panel" onclick={toggleRuns}>
    <span class="dot" aria-hidden="true"></span>ClaxBot<span class="bot-sr">{active ? ", working" : ", runs"}</span>
  </button>
{/if}</span>

<style>
  :global {
    .topbar .botbtn { flex: none; gap: 6px; font-weight: 600; }
    .botbtn .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--border-strong); }
    .botbtn.on .dot { background: var(--agent); }
    .botbtn.on { color: var(--agent-ink); }
    .topbar .botbtn[aria-expanded="true"] { background: var(--hover); }
    .bot-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
    .bot-banner-at { position: absolute; top: 0; left: 0; right: 0; z-index: 6; pointer-events: none; }
    .bot-banner-at .bbanner { pointer-events: auto; margin: 0; border-radius: 0; border-width: 0 0 1px; padding: 8px var(--gutter); box-shadow: var(--elev-lg); }
  }
</style>
