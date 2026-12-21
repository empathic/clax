<svelte:options css="injected" />

<script lang="ts" module>
  import { SvelteSet } from "svelte/reactivity";
  /** The threads whose earlier replies were unfolded, by thread ID, for the
   * page's life: a card drawn again (a new reply, a switch of view, a pin's
   * card) keeps them unfolded. */
  const earlierShown = new SvelteSet<string>();
  /** How long after a key posts from a reply box its thread's card takes
   * focus back into the box, when focus went nowhere else. */
  export const KEEP_REPLY_MS = 3000;
  /** The thread whose reply box a key posted from, until `until` (the shell's
   * clock): the post moves its card in a keyed list (the Threads tab's order
   * is by last activity) or mounts it anew (a timeline row moved to another
   * day), and a moved or replaced node loses focus, so the next keys would
   * reach the shell's shortcuts. A press anywhere ends it. */
  let keepReply: { id: string; until: number } | null = null;
</script>

<script lang="ts">
  import { type Snippet, tick } from "svelte";
  import { isSubmitKey } from "../view/composer-model";
  import { type Thread, type Viewer, anchorLabel as pickLabel, anchorTitle } from "../threads";
  import { relativeTime } from "../format";
  import { type HistoryEvent, type VersionTag, addressedNote, commentVersion, conversationOf } from "../view/history-model";
  import Clip from "./Clip.svelte";
  import Markdown from "./Markdown.svelte";
  import { plainText } from "../view/md-load.svelte";
  import { SEEN_AFTER_MS, authorLabel, pageLabel } from "../view/sidebar-model";
  import { after, now as clockNow } from "../clock";
  import { connKept } from "../conn-notice";
  import { failureText } from "../trouble";
  import { POST_FAILED } from "../failure";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { waitingLabel } from "../waiting";
  import { clock, midName, whose } from "../view/working-model";
  import { cardLinkLines, linkTag, remoteAuthor, remoteVersion } from "../view/linked-model";
  import type { AgentView } from "../view/working-model";
  import { type Dest, deliveryLine, foldReplies, primary as primaryOf, route as routeOf, sendable } from "../view/card-model";
  import { type Mentionable, type Segment, agentLabel, findMentions, isAgentName, segments } from "../view/mention-model";
  import type { OpenAgent } from "../view/agent-card";
  import AgentName from "./AgentName.svelte";
  import Clamp from "./Clamp.svelte";
  import MentionBox from "./MentionBox.svelte";
  import RouteLine from "./RouteLine.svelte";
  import { resolvedToast } from "./toasts.svelte";

  type Props = {
    t: Thread; n?: number; now: Date; me?: Viewer | null; selected: string | null; file: string | null;
    /** The thread's version-tagged events, oldest first. */
    history: HistoryEvent[];
    /** The thread's element changed in a later version but is still there. */
    outdated: boolean;
    /** The publishing agent's name, for `Send to @<agent>` when no agent is chosen or live. */
    agent: string;
    /** Who an `@` can name here (view/mention-model.ts `mentionables`): the
     * composer reads its mentions as the daemon routes them. */
    who?: Mentionable[];
    /** The reply box took the focus or an `@` was typed in it (MentionBox `onwant`). */
    onWant?(): void;
    /** The agents a Send can go to, the caller's own target (null: none
     * chosen; with live agents only other people's, the button opens its
     * menu), and `onChoose`, which remembers an agent chosen in the
     * composer's ▾ menu as that target. Without it, the card's Send goes to
     * the caller's target as `Send to @<agent>` (or `send`). */
    dests?: { agents: AgentView[]; target: string | null; names?: Map<string, string>; me?: string | null; own?: string | null; aid?: string; onChoose?(handle: string): void };
    /** The thread this viewer just posted: its head says New. */
    fresh?: boolean;
    /** When the thread was opened, relative to now. */
    when: string;
    /** An agent working on the thread now: replaces the waiting line. */
    marker?: { text: string; since: string } | null;
    /** The artifact's versions: an agent's reply says which one addressed the thread. */
    versions?: VersionTag[];
    /** The card has been at least half visible for a second (decided: Q4). */
    onSeen?(t: Thread): void;
    /** The card's box is ticked for a batch send (spec §8). */
    checked?: boolean;
    /** Ticks or unticks the card; `shift` asks for the range from the last one ticked. Without it the card has no box. */
    onToggle?(t: Thread, shift: boolean): void;
    /** The shared Send button, given the guarded send for its activation; without it, a plain Send to `agent`. */
    send?: Snippet<[(e: Event, act: () => void) => void]>;
    /** A thread of another page: folded to its summary until `fold.open`,
     * opened and folded in place by its head (Enter or Space), a click on
     * the folded card, or Escape inside it; a click never selects it. */
    fold?: { open: boolean; onToggle(open: boolean): void };
    /** Beside the folded card's anchor: its status, as the caller words it. */
    badge?: Snippet;
    /** More of the folded summary's line (where it was made, whether its pin is here). */
    meta?: Snippet;
    /** The card's own tools after its actions (Move…, Go to page ↗). */
    tools?: Snippet<[Thread]>;
    /** Fetches the clip's image instead of loading `t.clip_url` (the side panel's clips come through the worker). */
    clip?(t: Thread): Promise<string | null>;
    /** Read-only: no reply box, and no Resolve, Send or Reopen (the card's `tools` stay). */
    readOnly?: boolean;
    /** No reply box (the artifact's comments are off); Resolve, Send and Reopen stay. */
    noReply?: boolean;
    /** No Send (the viewer may not send here now); Resolve and Reopen stay. */
    noSend?: boolean;
    /** Other people writing a reply here now (the live layers), given the thread's ID. */
    writers?: Snippet<[string]>;
    /** Hears the reply box's text as it is typed, and "" once it is sent. */
    onReplyText?(t: Thread, text: string): void;
    /** The reply box's text when the card mounts (a draft its caller kept); empty by default. Told to no one. */
    draft?: string;
    /** Puts a thread this card resolved back as it was, `before` (the
     * resolve's toast's Undo); without it, `onResolve` of it resolved,
     * which reopens it. */
    onUndo?(before: Thread): void;
    /** `onResolve` resolves an open thread and reopens a resolved one. */
    /** `onReply` may answer a promise: the box empties once it settles well, and keeps the text, saying why, when it rejects. */
    /** `onSend`'s `to`: an agent's handle, null for any agent (no target), or, left out, the caller's own target. */
    /** Opens what an agent is, from its name on the card (owner chip, a reply's author, an @mention); else `agentCard.open` (view/agent-card.ts). */
    onagent?: OpenAgent;
    onSelect(t: Thread): void; onSend(t: Thread, to?: string | null): void; onResolve(t: Thread): void; onReply(t: Thread, body: string): void | Promise<unknown>; onHover?(t: Thread | null): void;
  };
  let { t, n, now, me, selected, file, fresh = false, history, outdated, agent, who = [], onWant, dests, when, marker = null, versions = [], onSeen, checked = false, onToggle, send: sendButton, fold, badge, meta, tools, clip, readOnly: ro = false, noReply = false, noSend = false, writers, onReplyText, draft = "", onagent, onSelect, onSend, onResolve, onUndo, onReply, onHover }: Props = $props();
  // A thread whose link ended is history here: read-only.
  const readOnly = $derived(ro || !!t.linked?.unlinked);
  const tag = $derived(linkTag(t));
  const elsewhere = $derived(remoteVersion(t));
  // Retry on the line of what was not sent (`retryCopies`, loaded with the
  // first press). The view of the thread Retry succeeded on: until a newer
  // view comes, what was not sent reads as sending again (the retry moves no
  // event). The view a Retry failed on, and why, said on the line until the
  // next press or a newer view.
  let retrying = $state(false);
  let retriedOn = $state.raw<Thread | null>(null);
  let retryFailed = $state.raw<{ on: Thread; text: string } | null>(null);
  const lines = $derived(cardLinkLines(t, retriedOn === t));
  const retry = async () => {
    if (!t.linked || retrying) return;
    retrying = true;
    retryFailed = null;
    const on = t;
    try {
      const failed = await (await import("./retry-request")).retryCopies(t.artifact_id, t.linked.remote_id);
      if (failed) retryFailed = { on, text: failed }; else retriedOn = on;
    } catch { retryFailed = { on, text: "Retry failed: Clax did not answer" }; } finally { retrying = false; }
  };
  // A thread about the whole artifact (anchor kind `artifact`) has no spot to name.
  const anchorLabel = (a: Thread["anchor"]) => (a.kind === "artifact" ? "The whole artifact" : pickLabel(a));
  // Read once: the box is the viewer's from then on.
  // svelte-ignore state_referenced_locally
  let reply = $state(draft);
  // Send, Resolve and Reply are consequential: on a tainted keyboard trail
  // they take only a pointer's click (`guardedAction`), and `hint` says so
  // until the trail clears.
  let hint: string | null = $state(null);
  $effect(() => keyboardTrail.onClear(() => { hint = null; }));
  let card: HTMLElement | undefined = $state();
  let head: HTMLButtonElement | undefined = $state();
  // A reply leaves the box once it is posted: when `onReply` answers a
  // promise, only once that settles well. A failed post keeps the text, and
  // why it failed shows beside the box until the next try.
  let replyErr: string | null = $state(null);
  let replying = false;
  /** Posts the box's text; answers whether it went. */
  const post = async (): Promise<boolean> => {
    const body = reply;
    if (!body.trim() || replying) return false;
    replyErr = null;
    const posted = () => { if (reply === body) { reply = ""; onReplyText?.(t, ""); } chosen = undefined; };
    const r = onReply(t, body);
    if (!(r instanceof Promise)) { posted(); return true; }
    replying = true;
    try { await r; posted(); return true; } catch (e) { replyErr = failureText(POST_FAILED, e); return false; } finally { replying = false; }
  };
  // The composer's one button (view/card-model.ts): it posts the text, sends
  // the thread, or both, as its label says; with no Send ready it opens the
  // menu. Where the menu chose (`chosen`) holds for this card until a post.
  let chosen: Dest | undefined = $state();
  let menuOpen = $state(false);
  const mentions = $derived(findMentions(reply, who));
  const fallback = $derived.by((): Dest | null => {
    if (!dests) return { kind: "any", fallback: true, label: agent };
    const target = dests.target;
    if (target) { const a = dests.agents.find(x => x.handle === target); return { kind: "agent", handle: target, name: a?.name ?? dests.names?.get(target) ?? target, fallback: true, plain: a?.builtin || !a?.name }; }
    return dests.agents.some(a => a.live) ? null : { kind: "any", fallback: true, label: agent };
  });
  const canSend = $derived(!noSend && !readOnly);
  // A chosen agent that is no longer live is no choice.
  const picked = $derived.by(() => { const c = chosen; return c?.kind === "agent" && dests && !dests.agents.some(a => a.live && a.handle === c.handle) ? undefined : c; });
  const action = $derived(primaryOf({ t, text: reply, mentions, chosen: picked, fallback, canSend }));
  const routeLine = $derived(routeOf({ t, text: reply, mentions, chosen: picked }));
  const toOf = (d: Dest): string | null | undefined => (d.kind === "none" || ("fallback" in d && d.fallback) ? undefined : d.kind === "any" ? null : d.handle);
  const go = (e: Event) => {
    const a = action;
    if (a.pick) { menuOpen = !menuOpen; return; }
    if (a.disabled) return;
    hint = guardedAction(e, a.post ? "reply" : "send", () => void (async () => {
      if (a.post && !(await post())) return;
      if (!a.send || a.send.kind === "none") return;
      // Sent, the button becomes a plain Reply, off while the box is empty: focus on the card goes to its box (else its head), not to <body>.
      if (card?.contains(document.activeElement)) (card.querySelector<HTMLElement>('textarea[aria-label="Reply"]') ?? head)?.focus();
      onSend(t, toOf(a.send));
    })());
  };
  // Resolve acts on the whole thread, from its head; every resolve shows a
  // toast whose Undo puts the thread back as it was.
  const resolveNow = (e: Event) => {
    hint = guardedAction(e, "resolve", () => {
      const before = t;
      onResolve(t);
      resolvedToast(n, () => (onUndo ? onUndo(before) : onResolve({ ...before, status: "resolved" })));
    });
  };
  // A reply left unsent goes with the card (the thread resolved, filtered
  // out, or on another page): others stop seeing it as a draft.
  $effect(() => () => { if (reply.trim()) onReplyText?.(t, ""); });
  // While the box holds text, the connection notice says what was written is kept.
  const uid = $props.id();
  $effect(() => {
    connKept(uid, !!reply.trim());
    return () => connKept(uid, false);
  });
  // Enter or the submit shortcut in Reply, and any activation of the Reply button.
  const replyKey = (e: KeyboardEvent) => {
    if (!isSubmitKey(e) && !(e.key === "Enter" && !e.isComposing && !e.shiftKey)) return;
    e.preventDefault();
    if (!reply.trim()) return;
    keepReply = { id: t.id, until: clockNow() + KEEP_REPLY_MS };
    addEventListener("pointerdown", () => { keepReply = null; }, { once: true, capture: true });
    go(e);
  };
  // Focus back into this thread's box after a post from its keys (`keepReply`),
  // once the card moved or mounted, and only while focus is nowhere else.
  const keepFocus = () => {
    const k = keepReply;
    if (!k || k.id !== t.id || clockNow() > k.until) return;
    const a = document.activeElement;
    if (a && a !== document.body) return;
    const box = card?.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]');
    if (!box) return;
    box.focus({ preventScroll: true });
    box.scrollIntoView?.({ block: "nearest" });
  };
  $effect(() => { void t; void reply; keepFocus(); void tick().then(keepFocus); });
  // A folded card is not looked at: what is in the fold has not been read.
  const seen = (el: HTMLElement) => {
    if (!onSeen || !open || typeof IntersectionObserver !== "function") return;
    let cancel = () => {};
    const io = new IntersectionObserver(([e]) => {
      cancel();
      if (e.intersectionRatio >= 0.5) cancel = after(SEEN_AFTER_MS, () => onSeen(t));
    }, { threshold: [0, 0.5] });
    io.observe(el);
    return () => { cancel(); io.disconnect(); };
  };
  // A sent thread has no Send: focus on the card moves to its head first, not to <body>.
  const guardSend = (e: Event, act: () => void) => {
    hint = guardedAction(e, "send", () => { if (card?.contains(document.activeElement)) head?.focus(); act(); });
  };
  // A viewer who reads none of its delivery (a visitor, or a person it
  // holds nothing of theirs for) reads only that it was sent (spec
  // 2026-10-08 §10).
  // Sent, but no agent is running to take it: it can be sent on (to ClaxBot,
  // or an agent started since), so the card offers Send again.
  const waiting = $derived(t.status === "open" && t.sent_to_agent ? waitingLabel(t.feedback_state, now) : null);
  // Where the send is, naming its agent (a button that opens the agent's card).
  const delivery = $derived(deliveryLine(t, now));
  const offerSend = $derived(sendable(t) && canSend);
  // The caller's own Send (the extension's panel), while the box is empty and the card has no menu of its own.
  const legacySend = $derived(!!sendButton && !dests && offerSend && !reply.trim());
  // Each version's "addressed it" among the comments, where it was published; the rest of the history at the foot.
  const convo = $derived(conversationOf(t.comments, history, versions, foldReplies(t.comments.length, earlierShown.has(t.id))));
  // The owner agent (spec 2026-10-08 §12, §26 (e)): its name, with its
  // person when it is not this viewer's (the owner's agents have none; a
  // viewer unknown is taken for the owner); the person shows on hover.
  const owner = $derived(t.owner?.live ? t.owner : null);
  const mine = $derived(!!owner && (me && !me.owner ? owner.person === me.public_id : owner.person === null));
  /** Comment `c`'s agent is this viewer's (the owner's agents have no person), as `authorLabel` reads it. */
  const agentMine = (c: Thread["comments"][number]) => (c.agent?.person === null ? !!me?.owner : c.agent?.person === me?.public_id);
  const open = $derived(!fold || fold.open);
  const replies = $derived(t.comments.length - 1);
  /** Folds or opens the card; focus left inside what folds goes to its head. */
  const toggle = (to: boolean) => { if (!to && card?.contains(document.activeElement)) head?.focus(); fold?.onToggle(to); };
  const body = $derived(`thread-${t.id}-body`);
  const escape = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !fold?.open || e.defaultPrevented) return;
    e.preventDefault();
    toggle(false);
  };
</script>

<!-- The card's header button is its keyboard path; a click anywhere else on the card is a pointer shortcut to the same action. -->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<article class={["thread-card", selected === t.id && "selected", fold && "far", !open && "folded"]} data-thread={t.id} bind:this={card}
  onclick={() => { if (!fold) onSelect(t); else if (!fold.open) toggle(true); }} onkeydown={escape} {@attach seen}
  onmouseenter={() => onHover?.(t)} onmouseleave={() => onHover?.(null)}>
  <header>
    {#if onToggle}<input type="checkbox" class="thread-check" {checked} aria-label={`Select thread ${n ?? ""} ${anchorLabel(t.anchor)}`.replace("  ", " ")}
      onclick={e => { e.stopPropagation(); onToggle(t, e.shiftKey); }} />{/if}
    {#if fold}
      <button type="button" class="card-head" bind:this={head} aria-expanded={fold.open} aria-controls={body}
        onclick={e => { e.stopPropagation(); toggle(!fold.open); }}
        ><span class="fold-caret" aria-hidden="true"></span><span class="anchor-label" title={anchorTitle(t.anchor, false)}>{anchorLabel(t.anchor)}</span>{@render badge?.()}{#if t.anchor.file !== file && t.anchor.kind !== "artifact"}<span class="file-label muted small" title={pageLabel(t.anchor.file)}>on {pageLabel(t.anchor.file)}</span>{/if}</button
      >{@render chip()}<span class="muted small when">{when}</span>
    {:else}
      <button type="button" class="card-head" bind:this={head} aria-pressed={selected === t.id} onclick={e => { e.stopPropagation(); onSelect(t); }}
        >{#if n !== undefined}<span class={["thread-num", t.status === "resolved" && "done"]}>{n}</span>{/if}{#if fresh}<span class="fresh-tag">New</span>{/if}<span class="anchor-label" title={anchorTitle(t.anchor)}>{anchorLabel(t.anchor)}</span
        >{#if outdated}<span class="vt out">outdated</span>{/if}{#if t.anchor.file !== file && t.anchor.kind !== "artifact"}<span class="file-label muted small" title={pageLabel(t.anchor.file)}>on {pageLabel(t.anchor.file)}</span>{/if}</button
      >{@render chip()}<span class="muted small when">{when}</span>
    {/if}
    <!-- Resolve closes the whole thread, so it sits in the thread's head, apart from the reply box. -->
    {#if open && !readOnly}
      {#if t.status === "open"}<button type="button" class="res" title="Close this thread: it stops needing anyone. You can undo it." onclick={e => { e.stopPropagation(); resolveNow(e); }}><span aria-hidden="true">{"✓ "}</span>Resolve thread</button>
      {:else}<button type="button" class="res" onclick={e => { e.stopPropagation(); hint = guardedAction(e, "reopen", () => onResolve(t)); }}>Reopen</button>{/if}
    {/if}
  </header>
  {#if !open}
    <div class="fold-sum" id={body}>
      <p class="fold-body">{plainText(t.comments[0]?.body ?? "")}</p>
      <p class="fold-meta"><span>{t.comments[0] ? authorLabel(t.comments[0], me) : ""}</span>{#if replies > 0}<span>{replies} {replies === 1 ? "reply" : "replies"}</span>{/if}{@render meta?.()}</p>
    </div>
  {:else}
    <div class="card-body" id={body}>
    {#if elsewhere}<p class="link-where small"><a href={elsewhere.url} target="_blank" rel="noopener noreferrer" onclick={e => e.stopPropagation()}>{elsewhere.label} ↗</a></p>{/if}
    {#if t.clip_url}{#if clip}<Clip load={() => clip(t)} />{:else}<Clip src={t.clip_url} />{/if}{/if}
    {#each convo.rows as row ("c" in row ? row.c.id : "e" in row ? `v${row.e.v}` : "earlier")}
      {#if "earlier" in row}
        {@const c = row.earlier}
        <button type="button" class="earlier" aria-expanded="false" onclick={e => { e.stopPropagation(); earlierShown.add(t.id); }}><span aria-hidden="true">⋯</span>{c} earlier {c === 1 ? "reply" : "replies"}</button>
      {:else if "e" in row}
        <p class="hist-at"><span class={["ev", row.e.agent && "agent"]}><span class="vt">v{row.e.v}</span>{" "}<b>{row.e.who}</b>{" "}{row.e.verb}</span></p>
      {:else}
      {@const c = row.c}
      {@const note = addressedNote(t, c, versions)}
      {@const v = commentVersion(t, c, versions)}
      {@const ra = remoteAuthor(c)}
      {@const cs = lines.comments.get(c.id)}
      {@const al = authorLabel(c, me)}
      <!-- An agent's reply is signed as its owner chip is: `@name`, which opens the agent's card (whose it is, its harness), with its person after it when it is not this viewer's; the whole label is its title. -->
      {@const an = !ra && c.author_kind === "agent" && c.agent?.name && isAgentName(c.agent.name) && al.startsWith(c.agent.name) ? c.agent.name : null}
      <div class={["msg", c.author_kind === "agent" ? "agent" : "you"]}>
        <p class="by"><b class="author">{#if ra}{ra.name}{:else if an}<AgentName name={an} {onagent} title={`${agentLabel(an)}${al.slice(an.length)}`} />{#if !agentMine(c)}<span class="op">{` · ${midName(c.agent?.person_name ?? "")}`}</span>{/if}{:else}{al}{/if}{#if ra}<span class="link-tag sm" title={`On ${ra.remote}`}>{ra.remote}</span>{/if}{#if note}<span class="addressed muted"><span class="sep">{" · "}</span>{`addressed in v${note}`}</span>{/if}{#if c.via_page}<span class="via-page muted small">{" · via the page"}</span>{/if}</b
          >{#if v !== null}<span class="vt">v{v}</span>{/if}<time class="muted small" datetime={c.created_at} title={new Date(c.created_at).toLocaleString()}>{relativeTime(c.created_at, now)}</time></p>
        <Clamp id={c.id}><Markdown text={c.body} class="body" marks={who.length ? s => segments(s, who) : undefined} mark={mention} /></Clamp>{#if c.turn}{#await import("./TurnMeta.svelte") then { default: TurnMeta }}<TurnMeta aid={t.artifact_id} tid={t.id} cid={c.id} turn={c.turn} />{/await}{/if}
        {#if cs}<p class={["link-state small", cs.failed && "failed"]}><span>{cs.text}</span>{#if cs.retry}{@render retryButton()}{/if}</p>{/if}
      </div>
      {/if}
    {/each}
    {@render writers?.(t.id)}
    <!-- The question module (loaded apart, for a person with an inbox) fills this with the questions asked in the thread. It is named by data-slot-thread, so the card stays the only element with its data-thread; a click on a question is its own, not the card's. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="thread-q-slot" data-slot-thread={t.id} onclick={e => e.stopPropagation()}></div>
    {#if marker}<p class="st ag"><span class="tok a work sm" aria-hidden="true"></span>{marker.text}<small>{clock(marker.since, now)}</small></p>
    {:else if delivery}<p class="st waiting" title={waiting ?? undefined}>{delivery.before}{#if delivery.agent}<AgentName name={delivery.agent} {onagent} />{/if}{delivery.after}</p>{/if}
    {#if lines.thread}
      <p class={["st link", lines.thread.failed && "failed"]}><span>{lines.thread.text}</span>{#if lines.thread.retry}{@render retryButton()}{/if}</p>
    {/if}
    {#if t.status === "resolved" && t.resolved_turn}{#await import("./TurnMeta.svelte") then { default: TurnMeta }}<TurnMeta aid={t.artifact_id} tid={t.id} turn={t.resolved_turn} />{/await}{/if}{#if convo.foot.length}
      <ul class="hist" aria-label="History">
        {#each convo.foot as e, i (i)}{#if i && e.v !== null}<li class="br" aria-hidden="true"></li>{/if}<li class={["ev", e.agent && "agent", i && e.v !== null && "nl"]}>{#if i}{" "}<span class="sep">·</span>{" "}{/if}{#if e.v !== null}<span class="vt">v{e.v}</span>{" "}{/if}<b>{e.who}</b>{" "}{e.verb}</li>{/each}
      </ul>
    {/if}
    {#if !readOnly && (!noReply || offerSend)}
    <!-- One box, one row of actions: who will hear of it, and the button that says what it does. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
    <form class={["reply", noReply && "bare"]} onclick={e => e.stopPropagation()} onsubmit={e => e.preventDefault()}>
      {#if !noReply}
        <MentionBox bind:value={reply} {who} onwant={onWant} label="Reply" placeholder="Reply… @agent sends it to an agent" onkeydown={replyKey} oninput={() => onReplyText?.(t, reply)} />
      {/if}
      <div class="cbar">
        {#if !noReply}
          <RouteLine r={routeLine} id={`${uid}-route`} />
        {/if}
        {#if legacySend}{@render sendButton!(guardSend)}{:else}
        <span class="split">
          <button type="button" class="primary go" data-shell-control={action.send || action.pick ? "send" : undefined} disabled={action.disabled}
            aria-haspopup={action.pick ? "menu" : undefined} aria-expanded={action.pick ? menuOpen : undefined} aria-describedby={noReply ? undefined : `${uid}-route`} title={action.label} onclick={go}>{action.label}</button>
          {#if dests && offerSend}
            <button type="button" class="primary dd" aria-label="Choose who it goes to" aria-haspopup="menu" aria-expanded={menuOpen} onclick={() => { menuOpen = !menuOpen; }}>▾</button>
          {/if}
          {#if menuOpen && dests}
            {#await import("./DestMenu.svelte") then { default: DestMenu }}
              <DestMenu agents={dests.agents} names={dests.names} me={dests.me} own={dests.own} aid={dests.aid} threads={[t.id]} current={action.send ?? picked ?? null}
                onChoose={d => { chosen = d; if (d.kind === "agent") dests?.onChoose?.(d.handle); }} onClose={() => { menuOpen = false; }} />
            {/await}
          {/if}
        </span>
        {/if}
      </div>
    </form>
    {/if}
    {@render actions()}
    <!-- Said when a key asked for an action on a trail the page may have steered (`keyboardTrail`), else why a reply did not post. -->
    <p class="act-hint" class:act-failed={!hint && !!replyErr} role="status">{hint ?? replyErr ?? ""}</p>
    </div>
  {/if}
  {#if !open && tools}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="actions" onclick={e => e.stopPropagation()}>{@render tools(t)}</div>
  {/if}
</article>

{#snippet chip()}{#if tag}<span class={["link-tag", tag.unlinked && "unlinked"]} title={tag.title}>{tag.label}</span>{/if}{#if owner}<span class="owner-chip" title={`${owner.name ? agentLabel(owner.name) : "agent"}, ${mine ? "your agent" : `${whose(owner.person_name ?? "")} agent`}`}><span class="on">{#if owner.name && isAgentName(owner.name)}<AgentName name={owner.name} {onagent} />{:else}{owner.name ?? "agent"}{/if}</span>{#if !mine}<span class="op">{` · ${midName(owner.person_name ?? "")}`}</span>{/if}</span>{/if}{/snippet}

<!-- A mention in a posted comment, as the composer drew it: an agent is a button that opens what it is; @agent and a person are marked text. -->
{#snippet mention(r: { text: string; mention: unknown })}{@const m = (r as Segment).mention}{#if m?.kind === "agent"}<AgentName name={m.name} mention text={r.text} {onagent} title={`${agentLabel(m.name)}: ${m.detail}`} />{:else if m?.kind === "any"}<span class="mention ag" title="@agent: the thread's agent while it runs, else the first agent free">{r.text}</span>{:else}<span class="mention" title={m?.kind === "person" ? `${m.name}: gets it in their inbox` : undefined}>{r.text}</span>{/if}{/snippet}

{#snippet retryButton()}{#if retryFailed?.on === t}<span class="retry-err" role="status">{retryFailed.text}</span>{/if}<button type="button" class="retry" disabled={retrying} onclick={e => { e.stopPropagation(); void retry(); }}>{retrying ? "Retrying…" : "Retry"}</button>{/snippet}

{#snippet actions()}
  {#if tools}
  <!-- Only stops a click on these controls from also selecting the card. -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="actions" onclick={e => e.stopPropagation()}>{@render tools(t)}</div>
  {/if}
{/snippet}

<!-- A card's styles (spec §8, "Thread sidebar") travel with it (injected on
     mount): the shell's lazy sidebar chunk and the side panel's lists. -->
<style>
  :global {
    .thread-card { background: var(--card); border: 1px solid var(--border); border-radius: var(--radius); padding: 11px 12px 10px; margin-bottom: 10px; cursor: pointer; transition: border-color var(--t), box-shadow var(--t); }
    .thread-card:hover { border-color: var(--border-hover); }
    .thread-q-slot:empty { display: none; }
    .thread-card.selected { border-color: var(--border-strong); box-shadow: var(--elev); }
    /* What this viewer just posted, until they act on it: a small tag in the people colour. */
    .fresh-tag { flex: none; display: inline-block; margin-right: 6px; padding: 0 6px; border-radius: 999px; background: var(--you); color: var(--on-you); font: 600 10.5px/16px var(--font); vertical-align: 1px; }
    .thread-card .card-head .fresh-tag { margin-right: 0; }
    .thread-card.far:not(.folded) { cursor: auto; }
    .thread-card header { display: flex; align-items: center; gap: 8px; margin-bottom: 8px; min-width: 0; }
    .thread-card .card-head { display: flex; gap: 8px; align-items: center; flex: 1 1 auto; width: auto; min-width: 0; min-height: 0; background: none; border: 0; padding: 0; color: var(--muted); text-align: left; font: 400 12.5px var(--font); }
    .thread-card .card-head:not(:disabled):hover { background-color: transparent; }
    .thread-card header .when { flex: none; color: var(--muted); }
    /* Resolve acts on the thread, so it sits in the thread's head, apart from the reply box. */
    .thread-card header .res { flex: none; min-height: 24px; padding: 2px 9px; font-size: 12px; color: var(--fg); white-space: nowrap; }
    /* The agent's name gives way; its person stays whole (phones have no hover). */
    /* A thread's number on its card is neutral (only pins take the people colour, view/pins-model.ts pinTone); resolved, grey. */
    .thread-card .card-head .thread-num { background: var(--card); color: var(--fg); box-shadow: inset 0 0 0 1.5px var(--border-strong); }
    .thread-card .card-head .thread-num.done { background: var(--band); box-shadow: none; }
    .thread-card .owner-chip { display: inline-flex; flex: 0 1 auto; max-width: 55%; min-width: 0; overflow: hidden; white-space: nowrap; padding: 0 7px; border-radius: 999px; font: 600 11.5px/18px var(--font); color: var(--agent-ink); background: var(--accent-tint); }
    .thread-card .md .mention { padding: 0 3px; border-radius: var(--radius-xs, 4px); background: var(--hover); font-weight: 600; }
    .thread-card .md .mention.ag { background: var(--accent-tint); color: var(--agent-ink); }
    .thread-card .owner-chip .agent-name { color: inherit; font-weight: inherit; margin: 0; padding: 0; overflow: hidden; text-overflow: ellipsis; max-width: 100%; }
    .thread-card .owner-chip .on { min-width: 3ch; overflow: hidden; text-overflow: ellipsis; }
    .thread-card .owner-chip .op { flex: none; white-space: pre; }
    .thread-card .anchor-label { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); }
    .thread-card.far .anchor-label { color: var(--fg); font-weight: 500; }
    .fold-caret::before { content: "▸"; color: var(--fg); font-size: 13px; line-height: 1; }
    .thread-card:not(.folded) .fold-caret::before { content: "▾"; }
    .fold-body { margin: 0; font-size: 13.5px; line-height: 1.5; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; overflow-wrap: anywhere; white-space: pre-wrap; }
    .fold-meta { display: flex; flex-wrap: wrap; gap: 2px 10px; margin: 4px 0 0; font-size: 12px; color: var(--muted); min-width: 0; }
    .fold-meta > span { min-width: 0; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .vt { font: 500 11px/16px var(--font); padding: 0 5px; border-radius: var(--radius-xs); color: var(--fg); background: var(--hover); white-space: nowrap; }
    .vt.out { color: var(--muted); }
    .msg { display: grid; gap: 3px; }
    .msg + .msg { margin-top: 10px; }
    .msg .by { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 8px; margin: 0; }
    .msg.agent .by { justify-content: flex-end; }
    .msg .by .vt { align-self: center; }
    .msg .author { font: 600 13px/20px var(--font); }
    .msg .author { min-width: 0; max-width: 100%; }
    .msg .author .op { font-weight: 400; color: var(--muted); }
    /* An agent's name ends in an ellipsis only when it is wider than the card (its title has it whole); what follows it wraps as a whole. */
    .msg .author > button.agent-name { display: inline-block; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; vertical-align: bottom; }
    .msg .author .op, .msg .author .addressed, .msg .author .via-page { white-space: nowrap; }
    .msg .body { margin: 0; font-size: 13.5px; line-height: 1.55; overflow-wrap: anywhere; }
    .msg .clamp { font-size: 13.5px; line-height: 1.55; }
    .msg.agent button.more { justify-self: end; margin: 0 -6px 0 0; }
    .thread-card .earlier { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 26px; margin: 10px 0; padding: 2px 8px; border: 1px dashed var(--border-hover); background: none; color: var(--muted); font: 500 12px/1.4 var(--font); border-radius: var(--radius-sm); }
    .thread-card .earlier:not(:disabled):hover { color: var(--fg); background: var(--hover); }
    .msg.you { border-left: 2px solid var(--you); padding: 1px 0 1px 10px; }
    .msg.agent { border-right: 2px solid var(--agent); padding: 1px 10px 1px 0; margin-left: 26px; text-align: right; }
    .msg.agent .author { color: var(--agent-ink); }
    .msg.agent .body { text-align: left; }
    .thread-card .st { display: flex; align-items: center; gap: 8px; margin: 10px 0 0; padding-top: 8px; border-top: 1px solid var(--border); font-size: 12px; color: var(--muted); }
    .thread-card .st.ag { color: var(--agent-ink); font: 600 13px/1.25 var(--font); } .thread-card .st small { font: 400 11.5px var(--mono); font-variant-numeric: tabular-nums; color: var(--muted); margin-left: auto; }
    .hist { display: flex; flex-wrap: wrap; gap: 4px 6px; margin: 9px 0 0; padding: 8px 0 0; list-style: none; border-top: 1px solid var(--border); font-size: 12px; color: var(--muted); line-height: 1.6; }
    .hist .sep { margin-right: 2px; }
    .hist .ev { white-space: nowrap; }
    /* Each version's events start a line; the "·" stays in the text, read and copied. */
    .hist .br { flex-basis: 100%; height: 0; }
    .hist .nl .sep { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .hist .ev b { font-weight: 600; color: var(--fg); }
    .hist .ev.agent .vt, .hist-at .ev.agent .vt { background: var(--accent-tint); color: var(--agent-ink); }
    .hist-at { margin: 8px 0; font-size: 12px; color: var(--muted); line-height: 1.6; }
    .hist-at .ev b { font-weight: 600; color: var(--fg); }
    .thread-card .actions { display: flex; flex-wrap: wrap; gap: 6px; justify-content: flex-end; margin-top: 8px; }
    .thread-card .actions button.primary { background: var(--accent); color: var(--on-accent); border-color: var(--accent); }
    .thread-card .actions button.primary:not(:disabled):hover { background: var(--accent-hover); border-color: var(--accent-hover); }
    /* The composer: one box, one row of actions; the primary button says what will happen. */
    .thread-card .reply { margin-top: 10px; border: 1px solid var(--border-hover); border-radius: var(--radius-sm); background: var(--card); cursor: auto; transition: border-color var(--t), box-shadow var(--t); }
    .thread-card .reply:focus-within { border-color: var(--border-strong); box-shadow: var(--elev); }
    .thread-card .reply.bare { border: 0; box-shadow: none; }
    .thread-card .reply.bare .cbar { border-top: 0; padding: 0; justify-content: flex-end; }
    .thread-card .ta { position: relative; }
    .thread-card .ta textarea, .thread-card .ta .ta-bk { margin: 0; padding: 8px 10px; font: 400 13.5px/1.5 var(--font); white-space: pre-wrap; overflow-wrap: anywhere; border: 0; width: 100%; box-sizing: border-box; letter-spacing: normal; }
    .thread-card .ta textarea { position: relative; display: block; resize: none; background: transparent; color: var(--fg); min-height: 36px; outline: none; box-shadow: none; border-radius: var(--radius-sm) var(--radius-sm) 0 0; }
    /* The action row: who hears of it, and the button. When both do not fit whole on one line, the button wraps under the route line (flex-wrap breaks on each item's whole width) and keeps its whole label; only a label wider than the card ends in an ellipsis, its whole text in its title. */
    .thread-card .cbar { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; padding: 6px; border-top: 1px solid var(--border); min-width: 0; }
    .thread-card .cbar > span.route { flex: 1 1 auto; min-width: 0; }
    .thread-card .split { display: inline-flex; position: relative; flex: 0 1 auto; min-width: 0; max-width: 100%; margin-left: auto; }
    /* A block, so its text can end in an ellipsis (a flex button clips it at both ends). */
    .thread-card .split .go { display: block; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
    .thread-card .split button.primary { background: var(--accent); color: var(--on-accent); border-color: var(--accent); white-space: nowrap; }
    .thread-card .split button.primary:not(:disabled):hover { background: var(--accent-hover); border-color: var(--accent-hover); }
    .thread-card .split .go:not(:last-child) { border-top-right-radius: 0; border-bottom-right-radius: 0; }
    .thread-card .split .dd { flex: none; min-width: 28px; padding: 0 6px; border-top-left-radius: 0; border-bottom-left-radius: 0; border-left-color: color-mix(in srgb, var(--on-accent) 35%, transparent); }
    .thread-card .link-tag { display: inline-flex; flex: none; align-items: center; padding: 0 7px; border-radius: 999px; font: 600 11px/18px var(--font); color: var(--muted); background: var(--hover); border: 1px solid var(--border); white-space: nowrap; max-width: 40%; overflow: hidden; text-overflow: ellipsis; }
    .thread-card .link-tag.unlinked { font-weight: 500; font-style: italic; }
    .thread-card .link-tag.sm { margin-left: 6px; font-size: 10.5px; line-height: 16px; vertical-align: 1px; max-width: none; }
    .thread-card .link-where { margin: 0 0 8px; }
    .thread-card .link-where a { color: var(--accent-ink); text-decoration: none; font-weight: 500; }
    .thread-card .link-where a:hover { text-decoration: underline; }
    .thread-card .link-state { margin: 0; color: var(--muted); font-style: italic; }
    .thread-card .link-state.failed, .thread-card .st.link.failed { color: var(--danger); font-style: normal; }
    .thread-card .link-state.failed { display: flex; align-items: center; gap: 8px; }
    .thread-card .retry { margin-left: auto; min-height: 24px; padding: 2px 10px; font-size: 12px; font-style: normal; color: var(--fg); }
    .thread-check { width: 18px; height: 18px; margin: 0; accent-color: var(--accent); flex: none; cursor: pointer; }
    .thread-card:has(.thread-check:checked) { border-color: var(--accent); box-shadow: inset 0 0 0 1px var(--accent); }
  }
</style>
