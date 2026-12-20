<svelte:options css="injected" />

<script lang="ts">
  // A pin's thread in place, over the frame beside its pin (Pins.svelte
  // places it): one compact head (its number, what it is anchored to, its
  // state, then "✓ Resolve", "Activity →" and ×; where the anchor label
  // would be narrower than `ANCHOR_MIN` beside those words, the two buttons
  // are ✓ and → alone, named and titled), and below it the drawer's
  // own thread card (ThreadCard.svelte, its head hidden here: this head
  // stands for it), with its messages and composer. Resolve here resolves
  // the thread as the drawer's does (`ctl.resolveThread`, the same Undo
  // toast, `ctl.undoResolve`) and closes the card; "Activity →" opens the
  // drawer on the thread and closes the card. The composer names and sends
  // as the drawer's: the same people and agents for its `@` list, the same
  // destinations for its menu; a Send with no destination chosen goes to
  // ClaxBot when chosen here, else the agent chosen, else this viewer's own
  // most recent live agent.
  import { COMMENTS_OFF } from "../failure";
  import { relativeTime } from "../format";
  import { type Thread, anchorLabel as pickLabel, resolvedByLabel } from "../threads";
  import { BOT, botView, sendToBot, withBot } from "../bot/send.svelte";
  import { type ArtifactController, type Loaded, type ViewState, commentsOff } from "../view/artifact-controller";
  import { agentName, historyOf, isOutdated } from "../view/history-model";
  import { needsTicking } from "../view/sidebar-model";
  import { type ThreadState, rowStatus } from "../view/timeline-model";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { agentNames, agentShown, threadAgent, threadMarker } from "../view/working-model";
  import { ownTarget, sendsFor } from "../view/send-menu";
  import { mentionables } from "../view/mention-model";
  import { headCompact } from "../view/pins-model";
  import ThreadCard from "./ThreadCard.svelte";
  import { ticker } from "./ticker.svelte";
  import { focusToastAction, resolvedToast } from "./toasts.svelte";

  type Props = {
    ctl: ArtifactController;
    s: ViewState & { data: Loaded };
    t: Thread;
    /** The pin's number. */
    n: number;
    /** The thread's state, as the drawer's timeline reads it. */
    threadState: ThreadState;
    onClose(): void;
  };
  let { ctl, s, t, n, threadState, onClose }: Props = $props();
  const clock = ticker(() => needsTicking([t]) || !!s.working.length, () => undefined, 30_000);
  const st = $derived(rowStatus(threadState));
  const label = $derived(t.anchor.kind === "artifact" ? "The whole artifact" : pickLabel(t.anchor));
  const agentsByHandle = $derived(agentNames(s.working, s.agents));
  const names = (by: string) => (by.startsWith("agent:") ? agentShown(agentName(by.slice(6)), by.slice(6)) : resolvedByLabel(by, s.me, t.resolved_by_name));
  const target = $derived(botView.chosen && botView.agent?.live ? BOT : s.sendTo ?? ownTarget(s.agents, sendsFor(s.agents, s.me)));
  const agent = $derived(target ? (target === BOT ? "ClaxBot" : agentsByHandle.get(target) ?? target) : s.data.artifact.owner_name || s.data.artifact.owner_harness || "agent");
  const send = (x: Thread, to?: string | null) => {
    if (to !== undefined) { if (to === BOT) void sendToBot(ctl, [x.id]); else ctl.sendThread(x, to); return; }
    if (target === BOT) { void sendToBot(ctl, [x.id]); return; }
    if (target && target !== s.sendTo) ctl.chooseTarget(target);
    ctl.sendThread(x);
  };
  // Who the composer's `@` can name and where its menu sends, as in the drawer (Sidebar.svelte).
  const own = $derived(sendsFor(s.agents, s.me));
  const who = $derived(mentionables(s.agents, s.data.artifact.participants?.people, { me: s.me?.public_id, owner: !!s.me?.owner, reach: s.reach, working: new Set(s.working.map(w => w.agent)) }));
  const choose = (h: string) => { botView.choose(ctl.id, h === BOT); if (h !== BOT) ctl.chooseTarget(h); };
  const dests = $derived({ agents: withBot(s.agents), target: target ?? null, names: agentsByHandle, me: s.me?.public_id, own, aid: s.me?.owner || s.me?.person ? t.artifact_id : undefined, onChoose: choose });
  // The head's Resolve is consequential, as the card's is: on a tainted
  // keyboard trail it takes only a pointer's click. It shows the drawer's
  // Undo toast, which puts the thread back exactly.
  let hint: string | null = $state(null);
  $effect(() => keyboardTrail.onClear(() => { hint = null; }));
  const resolve = (e: Event) => {
    hint = guardedAction(e, "resolve", () => {
      const before = t;
      ctl.resolveThread(t);
      onClose();
      resolvedToast(n, () => void ctl.undoResolve(before));
      // The card and its pin go with the resolve: focus goes to the toast's Undo rather than to <body>.
      focusToastAction();
    });
  };
  const off = $derived(commentsOff(s));
  const canResolve = $derived(t.status === "open" && !s.spectator);
  // The head's room: what its parts other than the anchor take with the two
  // buttons worded (their worded widths kept from when they last showed so),
  // against its width, decides `compact`; again on each resize and change.
  let head: HTMLDivElement | undefined = $state();
  let compact = $state(false);
  const worded = { res: 0, act: 0 };
  function fit() {
    if (!head) return;
    const kids = [...head.children] as HTMLElement[];
    const css = getComputedStyle(head);
    let rest = (parseFloat(css.columnGap) || 0) * (kids.length - 1);
    let unknown = false;
    for (const k of kids) {
      const m = getComputedStyle(k);
      const w = (parseFloat(m.marginLeft) || 0) + (parseFloat(m.marginRight) || 0);
      if (k.classList.contains("pc-anchor")) { rest += w; continue; }
      const key = k.classList.contains("pc-res") ? "res" : k.classList.contains("pc-act") ? "act" : null;
      if (key && !compact) worded[key] = k.offsetWidth;
      if (key && compact && !worded[key]) unknown = true;
      rest += w + (key ? worded[key] || k.offsetWidth : k.offsetWidth);
    }
    // A worded width not yet seen: show the words once to measure them.
    compact = !unknown && headCompact(head.clientWidth, rest);
  }
  $effect(() => {
    void st.text; void canResolve; void compact;
    fit();
  });
  $effect(() => {
    if (!head) return;
    const ro = new ResizeObserver(() => fit());
    ro.observe(head);
    return () => ro.disconnect();
  });
</script>

<div class={["pc-head", compact && "compact"]} bind:this={head}>
  <span class={["thread-num pc-n", t.status === "resolved" && "done"]}>{n}</span>
  <span class="pc-anchor" title={label}>{label}</span>
  <span class={["pc-st", st.act && "act"]}>{st.text}</span>
  {#if canResolve}<button type="button" class="ghost pc-res" aria-label={compact ? "Resolve" : undefined} title="Resolve: close this thread, so it stops needing anyone. You can undo it." onclick={resolve}>{#if compact}<span aria-hidden="true">✓</span>{:else}<span aria-hidden="true">✓ </span>Resolve{/if}</button>{/if}
  <button type="button" class="ghost pc-act" aria-label={compact ? "Activity" : undefined} title="Show this thread in Activity" onclick={() => { onClose(); ctl.showInDrawer(t); }}>{#if compact}<span aria-hidden="true">→</span>{:else}Activity <span aria-hidden="true">→</span>{/if}</button>
  <button type="button" class="ghost pc-x" aria-label="Close" title="Close (Esc)" onclick={onClose}>×</button>
</div>
{#if hint}<p class="act-hint" role="status">{hint}</p>{/if}
<ThreadCard {t} {n} now={clock.now} me={s.me} selected={null} file={s.file}
  history={historyOf(t, s.data.versions, names, { working: threadAgent(s.working, t.id, agentsByHandle), agents: agentsByHandle })}
  marker={threadMarker(s.working, t.id, agentsByHandle)} outdated={isOutdated(t, s.resolved[t.id], ctl.shown(s))} {agent}
  {who} onWant={() => ctl.wantReach()} dests={s.spectator ? undefined : dests} when={relativeTime(t.created_at, clock.now)} versions={s.data.versions} onSeen={x => ctl.look(x)}
  readOnly={!!s.spectator} noReply={off} noSend={off && s.data.artifact.may_resolve === false}
  onReplyText={(x, text) => ctl.liveView?.text(x.id, text)}
  onSelect={() => {}} onSend={send} onResolve={x => { ctl.resolveThread(x); if (x.status === "open") onClose(); }} onUndo={x => void ctl.undoResolve(x)} onReply={(x, body) => ctl.reply(x, body)} />
{#if off}<p class="muted small pc-off">{COMMENTS_OFF}.</p>{/if}

<style>
  :global {
    .pin-card { position: absolute; z-index: 6; pointer-events: auto; overflow: auto; overscroll-behavior: contain; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 8px 12px 10px; }
    /* The card scrolls within its cap (Pins.svelte, view/pins-model.ts cardPlace); its head and reply row stay in view, only the messages scroll between them. */
    .pin-card .pc-head { position: sticky; top: 0; z-index: 2; display: flex; align-items: center; gap: 4px; margin: -8px -6px 8px 0; padding-top: 8px; background: var(--raised); font-size: 12.5px; color: var(--muted); }
    .pin-card .thread-card .reply { position: sticky; bottom: 10px; z-index: 1; box-shadow: 0 10px 0 var(--raised), 0 -10px 8px -2px var(--raised); }
    .pin-card .thread-card .reply:focus-within { box-shadow: var(--elev), 0 10px 0 var(--raised), 0 -10px 8px -2px var(--raised); }
    /* Beside its state pill the number is neutral; resolved, grey. */
    .pin-card .pc-n { background: var(--card); color: var(--fg); box-shadow: inset 0 0 0 1.5px var(--border-strong); }
    .pin-card .pc-n.done { background: var(--band); box-shadow: none; }
    .pin-card .pc-anchor { flex: 1; min-width: 0; margin: 0 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .pin-card .pc-st { flex: none; padding: 0 7px; border-radius: 999px; font: 600 11.5px/18px var(--font); white-space: nowrap; background: var(--hover); color: var(--muted); }
    .pin-card .pc-st.act { background: var(--comment-hl); color: var(--you-ink); }
    .pin-card .pc-head button { flex: none; min-height: 24px; padding: 2px 6px; font-size: 12px; white-space: nowrap; color: var(--muted); }
    .pin-card .pc-head button:not(:disabled):hover { color: var(--fg); }
    .pin-card .pc-head .pc-x { width: 24px; padding: 0; font-size: 16px; }
    /* Icons alone where the words would squeeze the anchor label below its least. */
    .pin-card .pc-head.compact .pc-res, .pin-card .pc-head.compact .pc-act { width: 26px; padding: 0; font-size: 14px; }
    .pin-card .thread-card { border: 0; padding: 0; margin: 0; box-shadow: none; background: none; cursor: auto; }
    .pin-card .thread-card > header { display: none; }
    .pin-card .pc-off { margin: 6px 0 0; }
    /* At the card's width a by-line takes at most two lines: the name, its
       version and time on the first; "addressed in vN" (or "via the
       page") whole on the second. */
    .pin-card .msg .by .author { display: contents; }
    .pin-card .msg .by .addressed, .pin-card .msg .by .via-page { order: 1; }
    .pin-card .msg .by .addressed { flex-basis: 100%; }
    .pin-card .msg .by .addressed .sep { display: none; }
  }
</style>
