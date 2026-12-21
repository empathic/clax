<svelte:options css="injected" />

<script lang="ts">
  // A pin's thread in place, over the frame beside its pin (Pins.svelte
  // places it): one compact head (its number, what it is anchored to, its
  // state as a pill, then the buttons "✓ Resolve", "Activity →" and ×, each
  // resting as a button; where the anchor label would be narrower than
  // `ANCHOR_MIN` beside those words it is left out, and only where the words
  // alone do not fit are the two buttons ✓ and → alone, named and titled:
  // `headFit`), and below it the drawer's
  // own thread card (ThreadCard.svelte, its head hidden here: this head
  // stands for it), with its messages and composer. Resolve here resolves
  // the thread as the drawer's does (`ctl.resolveThread`, the same Undo
  // toast, `ctl.undoResolve`) and closes the card; "Activity →" opens the
  // drawer on the thread and closes the card, focus going to the thread's
  // head in the drawer (not back to the pin, whose focus opens its card). The composer names and sends
  // as the drawer's: the same people and agents for its `@` list, the same
  // destinations for its menu; a Send with no destination chosen goes to
  // ClaxBot when chosen here, else the agent chosen, else this viewer's own
  // most recent live agent.
  import { COMMENTS_OFF } from "../failure";
  import { relativeTime } from "../format";
  import { type Thread, anchorLabel as pickLabel, anchorTitle, resolvedByLabel } from "../threads";
  import { BOT, botView, sendToBot, withBot } from "../bot/send.svelte";
  import { type ArtifactController, type Loaded, type ViewState, commentsOff } from "../view/artifact-controller";
  import { agentName, historyOf, isOutdated } from "../view/history-model";
  import { needsTicking } from "../view/sidebar-model";
  import { type ThreadState, rowStatus } from "../view/timeline-model";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { agentNames, agentShown, threadAgent, threadMarker } from "../view/working-model";
  import { ownTarget, sendsFor } from "../view/send-menu";
  import { mentionables } from "../view/mention-model";
  import { type HeadFit, headFit } from "../view/pins-model";
  import ThreadCard from "./ThreadCard.svelte";
  import { replyDrafts } from "./reply-drafts";
  import { sidebarView } from "./sidebar-view.svelte";
  import { versionAsk } from "./version-ask.svelte";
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
    /** Closes the card; `back` false leaves focus where the caller puts it rather than on the pin. */
    onClose(back?: boolean): void;
  };
  let { ctl, s, t, n, threadState, onClose }: Props = $props();
  const clock = ticker(() => needsTicking([t]) || !!s.working.length, () => undefined, 30_000);
  const st = $derived(rowStatus(threadState));
  // A reply typed and left: kept for the thread's next card (here or in the
  // drawer) when the card closes; dropped when the viewer empties the box,
  // not when the card going takes its box away.
  function keepDraft(id: string, text: string) {
    if (text.trim()) { replyDrafts.set(id, text); return; }
    const box = document.querySelector<HTMLTextAreaElement>(`.pin-card .thread-card[data-thread="${CSS.escape(id)}"] textarea[aria-label="Reply"]`);
    if (box && box.value.trim() === "") replyDrafts.delete(id);
  }
  // "✓ vN", while version N is listed: a press shows its line in the timeline (the drawer open on it).
  const shownV = $derived(threadState.kind === "addressed" && s.data.versions.some(v => v.n === threadState.v) ? threadState.v : null);
  function showV() {
    if (shownV === null) return;
    const v = shownV;
    onClose(false);
    sidebarView.set("timeline");
    versionAsk.ask(v);
    if (!s.panel) ctl.togglePanel();
  }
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
  // The head's room: what its parts other than the anchor label take with
  // the two buttons worded (their worded widths kept from when they last
  // showed so), against its width, decides `fit` (`headFit`); again on each
  // resize and change.
  let head: HTMLDivElement | undefined = $state();
  let fit = $state<HeadFit>("full");
  const compact = $derived(fit === "compact");
  const worded = { res: 0, act: 0 };
  function refit() {
    if (!head) return;
    const all = [...head.children] as HTMLElement[];
    const anchor = all.find(k => k.classList.contains("pc-anchor"));
    // The close control is out of the head's flow (shown only while focused).
    const kids = all.filter(k => k !== anchor && !k.classList.contains("pc-x"));
    const gap = parseFloat(getComputedStyle(head).columnGap) || 0;
    const am = anchor ? getComputedStyle(anchor) : null;
    const slot = anchor ? gap + (parseFloat(am!.marginLeft) || 0) + (parseFloat(am!.marginRight) || 0) : 0;
    let rest = gap * (kids.length - 1);
    let unknown = false;
    for (const k of kids) {
      const m = getComputedStyle(k);
      const w = (parseFloat(m.marginLeft) || 0) + (parseFloat(m.marginRight) || 0);
      const key = k.classList.contains("pc-res") ? "res" : k.classList.contains("pc-act") ? "act" : null;
      if (key && !compact) worded[key] = k.offsetWidth;
      if (key && compact && !worded[key]) unknown = true;
      rest += w + (key ? worded[key] || k.offsetWidth : k.offsetWidth);
    }
    // A worded width not yet seen: show the words once to measure them.
    fit = unknown ? "full" : headFit(head.clientWidth, rest, slot, anchor?.scrollWidth);
  }
  $effect(() => {
    void st.text; void canResolve; void fit;
    refit();
  });
  $effect(() => {
    if (!head) return;
    const ro = new ResizeObserver(() => refit());
    ro.observe(head);
    return () => ro.disconnect();
  });
</script>

<div class={["pc-head", fit !== "full" && fit]} bind:this={head}>
  <span class={["thread-num pc-n", t.status === "resolved" && "done"]}>{n}</span>
  {#if t.anchor.kind === "artifact"}
    <span class="pc-anchor" title={anchorTitle(t.anchor)}>{label}</span>
  {:else}
    <button type="button" class="pc-anchor" title={anchorTitle(t.anchor)} aria-label={`${label}. Show it on the page`} onclick={() => ctl.showAnchor(t)}>{label}</button>
  {/if}
  {#if shownV !== null}
    <button type="button" class="pc-st pc-vlink" title={`Show v${shownV} in the timeline`} aria-label={`${st.hint}. Show v${shownV} in the timeline`} onclick={showV}>{st.text}</button>
  {:else}
    <span class={["pc-st", st.act && "act"]} title={st.hint}>{st.text}</span>
  {/if}
  {#if canResolve}<button type="button" class="pc-res" aria-label={compact ? "Resolve" : undefined} title="Resolve: close this thread, so it stops needing anyone. You can undo it." onclick={resolve}>{#if compact}<span aria-hidden="true">✓</span>{:else}<span aria-hidden="true">✓ </span>Resolve{/if}</button>{/if}
  <button type="button" class="pc-act" aria-label={compact ? "Activity" : undefined} title="Show this thread in Activity" onclick={() => { onClose(false); ctl.showInDrawer(t); }}>{#if compact}<span aria-hidden="true">→</span>{:else}Activity <span aria-hidden="true">→</span>{/if}</button>
  <!-- No × in the head: a press outside the card or Escape closes it. Its close control stays for the keyboard and assistive technology, shown only while focused. -->
  <button type="button" class="pc-x" aria-label="Close" title="Close (Esc)" onclick={() => onClose()}>×</button>
</div>
{#if hint}<p class="act-hint" role="status">{hint}</p>{/if}
<ThreadCard {t} {n} now={clock.now} me={s.me} selected={null} file={s.file}
  history={historyOf(t, s.data.versions, names, { working: threadAgent(s.working, t.id, agentsByHandle), agents: agentsByHandle })}
  marker={threadMarker(s.working, t.id, agentsByHandle)} bot={botView.claimed.includes(t.id)} outdated={isOutdated(t, s.resolved[t.id], ctl.shown(s))} {agent}
  {who} onWant={() => ctl.wantReach()} dests={s.spectator ? undefined : dests} when={relativeTime(t.created_at, clock.now)} versions={s.data.versions} onSeen={x => ctl.look(x)}
  readOnly={!!s.spectator} noReply={off} noSend={off && s.data.artifact.may_resolve === false}
  draft={replyDrafts.get(t.id)}
  onReplyText={(x, text) => { keepDraft(x.id, text); ctl.liveView?.text(x.id, text); }}
  onSelect={() => {}} onSend={send} onResolve={x => { ctl.resolveThread(x); if (x.status === "open") onClose(); }} onUndo={x => void ctl.undoResolve(x)} onReply={(x, body) => { const r = ctl.reply(x, body); void Promise.resolve(r).then(() => replyDrafts.delete(x.id), () => {}); return r; }} />
{#if off}<p class="muted small pc-off">{COMMENTS_OFF}.</p>{/if}

<style>
  :global {
    .pin-card { position: absolute; z-index: 6; pointer-events: auto; overflow: auto; overscroll-behavior: contain; background: var(--raised); border: 1px solid var(--border-hover); border-radius: var(--radius); box-shadow: var(--elev-lg); padding: 8px 12px 10px; }
    /* The card scrolls within its cap (Pins.svelte, view/pins-model.ts cardPlace); its head and reply row stay in view, only the messages scroll between them.
       Below the reply row the card's padding is filled, so nothing shows beneath it; above it a fade only while messages pass under it (`data-under`, Pins.svelte), never over a message at rest. */
    .pin-card .pc-head { position: sticky; top: 0; z-index: 2; display: flex; align-items: center; gap: 4px; margin: -8px -6px 8px 0; padding-top: 8px; background: var(--raised); font-size: 12.5px; color: var(--muted); }
    .pin-card .thread-card .reply { position: sticky; bottom: 10px; z-index: 1; box-shadow: 0 10px 0 var(--raised); }
    .pin-card .thread-card .reply:focus-within { box-shadow: var(--elev), 0 10px 0 var(--raised); }
    .pin-card[data-under] .thread-card .reply { box-shadow: 0 10px 0 var(--raised), 0 -10px 8px -2px var(--raised); }
    .pin-card[data-under] .thread-card .reply:focus-within { box-shadow: var(--elev), 0 10px 0 var(--raised), 0 -10px 8px -2px var(--raised); }
    /* Beside its state pill the number is neutral; resolved, grey. */
    .pin-card .pc-n { background: var(--card); color: var(--fg); box-shadow: inset 0 0 0 1.5px var(--border-strong); }
    .pin-card .pc-n.done { background: var(--band); box-shadow: none; }
    .pin-card .pc-anchor { flex: 1; min-width: 0; margin: 0 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

    .pin-card .pc-st { flex: none; padding: 0 7px; border-radius: 999px; font: 600 11.5px/18px var(--font); white-space: nowrap; background: var(--hover); color: var(--muted); }
    .pin-card .pc-st.act { background: var(--comment-hl); color: var(--you-ink); }

    /* The head's buttons rest as buttons, a hairline chip each, so they read
       as pressable beside the state pill, which is a filled pill with no edge. */
    .pin-card .pc-head button { flex: none; gap: 4px; min-height: 24px; padding: 2px 7px; border-color: var(--border-hover); border-radius: var(--radius-xs); background: var(--card); font-size: 12px; white-space: nowrap; color: var(--fg); }
    .pin-card .pc-head button:not(:disabled):hover { border-color: var(--border-strong); background: var(--hover); }
    /* The anchor label and a "✓ vN" pill are buttons that keep their look: the label shrinks to its ellipsis, the pill stays a pill. */
    .pin-card .pc-head button.pc-anchor, .pin-card .pc-head button.pc-anchor:not(:disabled):hover { display: block; flex: 1; min-width: 0; min-height: 0; padding: 0; border: 0; background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .pin-card .pc-head button.pc-anchor:not(:disabled):hover { color: var(--fg); text-decoration: underline; text-underline-offset: 2px; }
    .pin-card .pc-head button.pc-vlink, .pin-card .pc-head button.pc-vlink:not(:disabled):hover { flex: none; min-height: 0; padding: 0 7px; border: 0; border-radius: 999px; background: var(--hover); color: var(--muted); font: 600 11.5px/18px var(--font); cursor: pointer; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 40%, transparent); text-underline-offset: 2px; }
    .pin-card .pc-head button.pc-vlink:not(:disabled):hover { color: var(--fg); text-decoration-color: currentColor; }
    /* Out of sight until focused (Tab reaches it last in the head), then in the card's top right corner. */
    .pin-card .pc-head .pc-x { position: absolute; top: 4px; right: 4px; width: 24px; padding: 0; font-size: 15px; color: var(--muted); clip-path: inset(50%); }
    .pin-card .pc-head .pc-x:focus-visible { clip-path: none; }
    /* Without the anchor label: its place, empty, keeps the pill and buttons at the head's end. */
    .pin-card .pc-head.bare .pc-anchor { visibility: hidden; }
    /* Icons alone where even the words do not fit. */
    .pin-card .pc-head.compact .pc-res, .pin-card .pc-head.compact .pc-act { width: 26px; padding: 0; font-size: 13px; }
    .pin-card .thread-card { border: 0; padding: 0; margin: 0; box-shadow: none; background: none; cursor: auto; }
    .pin-card .thread-card > header { display: none; }
    /* Its reply box grows less far than elsewhere: the card's messages keep the room. */
    .pin-card .thread-card .ta > textarea { max-height: calc(5 * 1.5em + 16px); }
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
