<script lang="ts">
  // The artifact view's closed sidebar: the strip (Rail.svelte) on the edge
  // the drawer docks to, wired to the controller; activating it expands the
  // Activity drawer. The timeline it draws is the sidebar's (timeline-model.ts),
  // over the same threads, versions, agents at work and ClaxBot's threads.
  // It comes in the sidebar's chunk, after the first paint (`loadSidebar`,
  // sidebar-chunk.ts); the sidebar island holds its box until then.
  // The plot's height, which says how many lines fit, is measured here.
  // While the drawer stays collapsed the strip tells of what happens: a
  // comment this view posts (the drawer does not open for it:
  // ArtifactController.submitDraft, `posted`), an agent's reply on a thread,
  // a send of the thread it told of, a new version. Each marks the strip
  // (`fresh`) until the drawer opens, which takes the strip away, and puts
  // the box beside it (StripFlag.svelte) that says what happened, with
  // Send (for a comment sent to no one, to the agent a Send goes to, as the
  // sidebar's: ShellSidebar.svelte) and Show. Show, and a press on a
  // version's fly-out, open the drawer there. The strip's foot carries the
  // Pins switch, as the open drawer's tab row and the more menu do.
  import { untrack } from "svelte";
  import { BOT, botView, sendToBot } from "../bot/send.svelte";
  import type { ArtifactController, Loaded, ViewState } from "../view/artifact-controller";
  import { ownTarget, sendsFor } from "../view/send-menu";
  import { sidebarSections } from "../view/sidebar-model";
  import { type Flag, type News, type Seen, flagOf, news } from "../view/strip-model";
  import { timeline } from "../view/timeline-model";
  import { asking } from "./asking.svelte";
  import { drawer, motion } from "./drawer.svelte";
  import Rail from "./Rail.svelte";
  import StripFlag from "./StripFlag.svelte";
  import { openAgentCard } from "./agent-card.svelte";
  import { agentNames, agentShown, barWork, sameNames } from "../view/working-model";
  import { agentMark } from "../view/agent-display";
  import { attachedThreads, pinsSwitch } from "../view/pins-model";
  import { sidebarView } from "./sidebar-view.svelte";

  let { ctl, s }: { ctl: ArtifactController; s: ViewState & { data: Loaded } } = $props();
  // Each input on its own, so the timeline is computed again only when one
  // of them is a new value, not on every change of the controller's state.
  const threads = $derived(s.threads);
  const versions = $derived(s.data.versions);
  const working = $derived(s.working);
  const claimed = $derived(botView.claimed);
  const me = $derived(s.me);
  // Agents by handle, as the shell names them (ClaxBot too): the box writes each as `@name`,
  // the timeline a version's publisher. An equal map keeps the last one (`sameNames`).
  let lastNames: Map<string, string> | undefined;
  const names = $derived((lastNames = sameNames(lastNames, new Map(agentNames(working, s.agents)).set(BOT, "ClaxBot"))));
  const tl = $derived(timeline({ threads, versions, working, claimed, me, names }));
  let height = $state(0);
  let box: HTMLElement | undefined;
  // Expanding puts the drawer in the strip's place, taking the strip's
  // controls away: when the strip held focus, focus goes on to the drawer's
  // collapse control, in the same corner, which collapses it again (as that
  // hands focus back to the strip's expand control, DrawerChrome.svelte),
  // once the drawer is in the island.
  // It stops looking once the drawer is there, or the strip is back without
  // it, and at the latest once the strip has gone: the drawer takes its
  // place in the same update, so a last look follows that update, and none
  // after it.
  let waiting: MutationObserver | null = null;
  const open = (act: () => void = () => ctl.togglePanel()) => {
    const island = box?.parentElement;
    const held = !!box?.contains(document.activeElement);
    motion.mark();
    act();
    if (!held || !island) return;
    const go = () => { const b = island.querySelector<HTMLElement>(".drawer button.drawer-toggle"); b?.focus(); return !!b; };
    if (go()) return;
    waiting?.disconnect();
    const mo = new MutationObserver(() => { if (go() || island.querySelector(".rail-toggle")) mo.disconnect(); });
    mo.observe(island, { childList: true, subtree: true });
    waiting = mo;
  };
  $effect(() => () => {
    const mo = waiting;
    waiting = null;
    // Its records of this update reach it first, in their own microtask.
    if (mo) queueMicrotask(() => mo.disconnect());
  });
  // The pins' numbers, which the box and the fly-outs name threads by.
  const numbers = $derived(sidebarSections(threads, s.resolved, s.file, f => ctl.holds(f, s)).numbers);
  const posted = $derived(s.posted ?? null);
  let fresh = $state(false);
  let flag: (Flag & { key: number }) | null = $state(null);
  let key = 0;
  // svelte-ignore state_referenced_locally
  let seen: Seen = { threads, versions, claimed };
  // svelte-ignore state_referenced_locally
  let told = posted;
  // Where the box's own Send went: a thread sent to no agent in particular
  // has no owner until one takes it, so the box names the agent it went to.
  let sentTo: { tid: string; to: string } | null = null;
  const tell = (x: News) => {
    const n = x.kind === "sent" && !x.to && sentTo?.tid === x.tid ? { ...x, to: sentTo.to } : x;
    flag = { ...flagOf(n, id => numbers.get(id), id => threads.find(t => t.id === id), names, claimed), key: ++key };
    fresh = true;
  };
  $effect(() => {
    const now: Seen = { threads, versions, claimed };
    const mine = posted;
    const list = news(seen, now, untrack(() => names));
    seen = now;
    untrack(() => {
      // This view's post leads; a send tells only of the thread the box is about.
      if (mine && mine !== told) { told = mine; tell({ kind: "posted", tid: mine }); return; }
      const n = list.find(x => x.kind !== "sent" || x.tid === flag?.tid);
      if (n) tell(n);
    });
  });
  const target = $derived(botView.chosen && botView.agent?.live ? BOT : s.sendTo ?? ownTarget(s.agents, sendsFor(s.agents, s.me)));
  const send = (tid: string | null) => {
    const t = threads.find(x => x.id === tid);
    if (!t) return;
    sentTo = target ? { tid: t.id, to: target } : null;
    if (target === BOT) { void sendToBot(ctl, [t.id]); return; }
    if (target && target !== s.sendTo) ctl.chooseTarget(target);
    ctl.sendThread(t);
  };
  // Opens the drawer on thread `tid` (`showInDrawer`: selected, brought to the
  // top of the list and its head focused), or as it is.
  const show = (tid: string | null) => {
    const t = tid ? threads.find(x => x.id === tid) : undefined;
    if (!t) { open(); return; }
    motion.mark();
    ctl.showInDrawer(t);
  };
  // The newest working agent, whose token the strip shows under its counts, titled with the whole sentence.
  const work = $derived(barWork(working, names, numbers, new Date()));
  const stripAgent = $derived.by(() => {
    if (!work) return null;
    const a = s.agents.find(x => x.handle === work.agent), w = working.find(x => x.agent === work.agent);
    return { mark: agentMark(a ? a.name : w?.name, a?.harness ?? w?.harness ?? ""), text: work.text };
  });
  const plot = (el: HTMLElement) => {
    box = el;
    const at = el.querySelector<HTMLElement>(".rail-plot");
    if (!at) return;
    const on = () => { height = at.clientHeight; };
    on();
    if (typeof ResizeObserver !== "function") return;
    const ro = new ResizeObserver(on);
    ro.observe(at);
    return () => ro.disconnect();
  };
</script>

<aside class="rail" aria-label="Activity" {@attach plot}>
  <Rail {tl} side={drawer.prefs.layout === "left" ? "left" : "right"} working={s.working.length > 0} asking={asking.current} {height} onOpen={() => open()}
    {threads} {numbers} {fresh} onShow={show} onThreads={() => open(() => { sidebarView.set("threads"); ctl.togglePanel(); })} pins={s.deleted ? null : pinsSwitch(s.pins, attachedThreads(s.threads, s.resolved, s.file).length, () => ctl.togglePins())} agent={stripAgent} onAgent={a => { if (work) openAgentCard(work.agent, a); }} />
  <!-- The box's status region is here with the strip, before any box: a region inserted with its text already in it is not announced. -->
  <div class="strip-flag-at" role="status">
    {#if flag}
      <StripFlag {flag} side={drawer.prefs.layout === "left" ? "left" : "right"} sendLabel={`Send to ${target ? agentShown(names.get(target) ?? target) : "@agent"}`}
        onSend={() => send(flag?.tid ?? null)} onShow={() => show(flag?.tid ?? null)} onGone={() => { flag = null; }} />
    {/if}
  </div>
</aside>
