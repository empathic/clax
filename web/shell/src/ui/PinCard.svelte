<svelte:options css="injected" />

<script lang="ts">
  // A pin's thread in place, over the frame beside its pin (Pins.svelte
  // places it): one compact head (its number, what it is anchored to, its
  // state, then "✓ Resolve", "Activity →" and ×), and below it the drawer's
  // own thread card (ThreadCard.svelte, its head hidden here: this head
  // stands for it), with its messages and reply box. Resolve here resolves
  // the thread as the drawer's does (`ctl.resolveThread`) and closes the
  // card; "Activity →" opens the drawer on the thread and closes the card.
  // A Send goes where the drawer's does: ClaxBot when chosen here, else the
  // agent chosen, else this viewer's own most recent live agent.
  import { COMMENTS_OFF } from "../failure";
  import { relativeTime } from "../format";
  import { type Thread, anchorLabel as pickLabel, resolvedByLabel } from "../threads";
  import { BOT, botView, sendToBot } from "../bot/send.svelte";
  import { type ArtifactController, type Loaded, type ViewState, commentsOff } from "../view/artifact-controller";
  import { agentName, historyOf, isOutdated } from "../view/history-model";
  import { needsTicking } from "../view/sidebar-model";
  import { type ThreadState, rowStatus } from "../view/timeline-model";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { agentNames, threadAgent, threadMarker } from "../view/working-model";
  import { ownTarget, sendsFor } from "../view/send-menu";
  import ThreadCard from "./ThreadCard.svelte";
  import { ticker } from "./ticker.svelte";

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
  const names = (by: string) => (by.startsWith("agent:") ? agentName(by.slice(6)) : resolvedByLabel(by, s.me, t.resolved_by_name));
  const target = $derived(botView.chosen && botView.agent?.live ? BOT : s.sendTo ?? ownTarget(s.agents, sendsFor(s.agents, s.me)));
  const agent = $derived(target ? (target === BOT ? "ClaxBot" : agentsByHandle.get(target) ?? target) : s.data.artifact.owner_name || s.data.artifact.owner_harness || "agent");
  const send = (x: Thread) => {
    if (target === BOT) { void sendToBot(ctl, [x.id]); return; }
    if (target && target !== s.sendTo) ctl.chooseTarget(target);
    ctl.sendThread(x);
  };
  // The head's Resolve is consequential, as the card's is: on a tainted keyboard trail it takes only a pointer's click.
  let hint: string | null = $state(null);
  $effect(() => keyboardTrail.onClear(() => { hint = null; }));
  const resolve = (e: Event) => { hint = guardedAction(e, "resolve", () => { ctl.resolveThread(t); onClose(); }); };
  const off = $derived(commentsOff(s));
</script>

<div class="pc-head">
  <span class="thread-num pc-n">{n}</span>
  <span class="pc-anchor" title={label}>{label}</span>
  <span class={["pc-st", st.act && "act"]}>{st.text}</span>
  {#if t.status === "open" && !s.spectator}<button type="button" class="ghost" title="Resolve this thread" onclick={resolve}>✓ Resolve</button>{/if}
  <button type="button" class="ghost" title="Show this thread in Activity" onclick={() => { onClose(); ctl.showInDrawer(t); }}>Activity <span aria-hidden="true">→</span></button>
  <button type="button" class="ghost pc-x" aria-label="Close" title="Close (Esc)" onclick={onClose}>×</button>
</div>
{#if hint}<p class="act-hint" role="status">{hint}</p>{/if}
<ThreadCard {t} {n} now={clock.now} me={s.me} selected={null} file={s.file}
  history={historyOf(t, s.data.versions, names, { working: threadAgent(s.working, t.id, agentsByHandle) })}
  marker={threadMarker(s.working, t.id, agentsByHandle)} outdated={isOutdated(t, s.resolved[t.id], ctl.shown(s))} {agent}
  when={relativeTime(t.created_at, clock.now)} versions={s.data.versions} onSeen={x => ctl.look(x)}
  readOnly={!!s.spectator} noReply={off} noSend={off && s.data.artifact.may_resolve === false}
  onReplyText={(x, text) => ctl.liveView?.text(x.id, text)}
  onSelect={() => {}} onSend={send} onResolve={x => { ctl.resolveThread(x); if (x.status === "open") onClose(); }} onReply={(x, body) => ctl.reply(x, body)} />
{#if off}<p class="muted small pc-off">{COMMENTS_OFF}.</p>{/if}

<style>
  :global {
    .pin-card { position: absolute; z-index: 6; pointer-events: auto; overflow: auto; overscroll-behavior: contain; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 8px 12px 10px; }
    .pin-card .pc-head { display: flex; align-items: center; gap: 4px; margin: 0 -6px 8px 0; font-size: 12.5px; color: var(--muted); }
    .pin-card .pc-n { background: var(--hover); color: var(--fg); }
    .pin-card .pc-anchor { flex: 1; min-width: 0; margin: 0 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .pin-card .pc-st { flex: none; padding: 0 7px; border-radius: 999px; font: 600 11.5px/18px var(--font); white-space: nowrap; background: var(--hover); color: var(--muted); }
    .pin-card .pc-st.act { background: var(--comment-hl); color: var(--you-ink); }
    .pin-card .pc-head button { flex: none; min-height: 24px; padding: 2px 6px; font-size: 12px; white-space: nowrap; color: var(--muted); }
    .pin-card .pc-head button:not(:disabled):hover { color: var(--fg); }
    .pin-card .pc-head .pc-x { width: 24px; padding: 0; font-size: 16px; }
    .pin-card .thread-card { border: 0; padding: 0; margin: 0; box-shadow: none; background: none; cursor: auto; }
    .pin-card .thread-card > header { display: none; }
    .pin-card .pc-off { margin: 6px 0 0; }
  }
</style>
