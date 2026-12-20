<svelte:options css="injected" />

<script lang="ts">
  import type { Snippet } from "svelte";
  import { isSubmitKey } from "../view/composer-model";
  import { type Thread, type Viewer, anchorLabel as pickLabel } from "../threads";
  import { relativeTime } from "../format";
  import { type HistoryEvent, type VersionTag, addressedNote, commentVersion } from "../view/history-model";
  import Clip from "./Clip.svelte";
  import Markdown from "./Markdown.svelte";
  import { plainText } from "../view/md-load.svelte";
  import { SEEN_AFTER_MS, authorLabel, pageLabel } from "../view/sidebar-model";
  import { after } from "../clock";
  import { connKept } from "../conn-notice";
  import { failureText } from "../trouble";
  import { POST_FAILED } from "../failure";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { waitingLabel } from "../waiting";
  import { clock, midName, whose } from "../view/working-model";
  import { cardLinkLines, linkTag, remoteAuthor, remoteVersion } from "../view/linked-model";
  import { openAgentCard } from "./agent-card.svelte";

  type Props = {
    t: Thread; n?: number; now: Date; me?: Viewer | null; selected: string | null; file: string | null;
    /** The thread's version-tagged events, oldest first. */
    history: HistoryEvent[];
    /** The thread's element changed in a later version but is still there. */
    outdated: boolean;
    /** The publishing agent's name, for `Send to <agent>`. */
    agent: string;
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
    /** `onResolve` resolves an open thread and reopens a resolved one. */
    /** `onReply` may answer a promise: the box empties once it settles well, and keeps the text, saying why, when it rejects. */
    onSelect(t: Thread): void; onSend(t: Thread): void; onResolve(t: Thread): void; onReply(t: Thread, body: string): void | Promise<unknown>; onHover?(t: Thread | null): void;
  };
  let { t, n, now, me, selected, file, history, outdated, agent, when, marker = null, versions = [], onSeen, checked = false, onToggle, send: sendButton, fold, badge, meta, tools, clip, readOnly: ro = false, noReply = false, noSend = false, writers, onReplyText, draft = "", onSelect, onSend, onResolve, onReply, onHover }: Props = $props();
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
  const send = () => {
    const body = reply;
    if (!body.trim() || replying) return;
    replyErr = null;
    const posted = () => { if (reply === body) { reply = ""; onReplyText?.(t, ""); } };
    const r = onReply(t, body);
    if (!(r instanceof Promise)) { posted(); return; }
    replying = true;
    r.then(posted, e => { replyErr = failureText(POST_FAILED, e); }).finally(() => { replying = false; });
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
    hint = guardedAction(e, "reply", send);
  };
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
  const stranded = $derived(t.status === "open" && !!t.sent_to_agent && t.feedback_state?.state === "agent_ended");
  const label = $derived(t.status === "open" && t.sent_to_agent ? waitingLabel(t.feedback_state, now) ?? `sent to ${t.owner?.name ?? "an agent"}` : null);
  // The owner agent (spec 2026-10-08 §12, §26 (e)): its name, with its
  // person when it is not this viewer's (the owner's agents have none; a
  // viewer unknown is taken for the owner); the person shows on hover.
  const owner = $derived(t.owner?.live ? t.owner : null);
  const mine = $derived(!!owner && (me && !me.owner ? owner.person === me.public_id : owner.person === null));
  /** A press on the owner chip (inside the head's button) opens its agent's card instead. */
  const chipPress = (e: MouseEvent) => {
    const chip = owner && (e.target as Element).closest(".owner-chip");
    if (!chip || !owner) return false;
    e.stopPropagation();
    openAgentCard(owner.handle ?? owner.name ?? "", chip);
    return true;
  };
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
        onclick={e => { if (chipPress(e)) return; e.stopPropagation(); toggle(!fold.open); }}
        ><span class="fold-caret" aria-hidden="true"></span><span class="anchor-label">{anchorLabel(t.anchor)}</span>{@render badge?.()}{#if t.anchor.file !== file && t.anchor.kind !== "artifact"}<span class="file-label muted small" title={pageLabel(t.anchor.file)}>on {pageLabel(t.anchor.file)}</span>{/if}{@render chip()}<span class="muted small">{when}</span
      ></button>
    {:else}
      <button type="button" class="card-head" bind:this={head} aria-pressed={selected === t.id} onclick={e => { if (chipPress(e)) return; e.stopPropagation(); onSelect(t); }}
        >{#if n !== undefined}<span class="thread-num">{n}</span>{/if}<span class="anchor-label">{anchorLabel(t.anchor)}</span
        >{#if outdated}<span class="vt out">outdated</span>{/if}{#if t.anchor.file !== file && t.anchor.kind !== "artifact"}<span class="file-label muted small" title={pageLabel(t.anchor.file)}>on {pageLabel(t.anchor.file)}</span>{/if}{@render chip()}<span class="muted small">{when}</span
      ></button>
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
    {#each t.comments as c (c.id)}
      {@const note = addressedNote(t, c, versions)}
      {@const v = commentVersion(t, c, versions)}
      {@const ra = remoteAuthor(c)}
      {@const cs = lines.comments.get(c.id)}
      <div class={["msg", c.author_kind === "agent" ? "agent" : "you"]}>
        <p class="by"><b class="author">{#if !ra && c.agent}<button type="button" class="agent-name" aria-haspopup="dialog" onclick={e => { e.stopPropagation(); openAgentCard(c.agent!.name, e.currentTarget); }}>{authorLabel(c, me)}</button>{:else}{ra ? ra.name : authorLabel(c, me)}{/if}{#if ra}<span class="link-tag sm" title={`On ${ra.remote}`}>{ra.remote}</span>{/if}{#if note}<span class="addressed muted">{` · addressed in v${note}`}</span>{/if}{#if c.via_page}<span class="via-page muted small">{" · via the page"}</span>{/if}</b
          >{#if v !== null}<span class="vt">v{v}</span>{/if}<time class="muted small" datetime={c.created_at} title={new Date(c.created_at).toLocaleString()}>{relativeTime(c.created_at, now)}</time></p>
        <Markdown text={c.body} class="body" />
        {#if cs}<p class={["link-state small", cs.failed && "failed"]}><span>{cs.text}</span>{#if cs.retry}{@render retryButton()}{/if}</p>{/if}
      </div>
    {/each}
    {@render writers?.(t.id)}
    <!-- The question module (loaded apart, for a person with an inbox) fills this with the questions asked in the thread. It is named by data-slot-thread, so the card stays the only element with its data-thread; a click on a question is its own, not the card's. -->
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="thread-q-slot" data-slot-thread={t.id} onclick={e => e.stopPropagation()}></div>
    {#if marker}<p class="st ag"><span class="tok a work sm" aria-hidden="true"></span>{marker.text}<small>{clock(marker.since, now)}</small></p>
    {:else if label}<p class="st waiting">{label}</p>{/if}
    {#if lines.thread}
      <p class={["st link", lines.thread.failed && "failed"]}><span>{lines.thread.text}</span>{#if lines.thread.retry}{@render retryButton()}{/if}</p>
    {/if}
    {#if history.length}
      <ul class="hist" aria-label="History">
        {#each history as e, i (i)}{#if i && e.v !== null}<li class="br" aria-hidden="true"></li>{/if}<li class={["ev", e.agent && "agent", i && e.v !== null && "nl"]}>{#if i}{" "}<span class="sep">·</span>{" "}{/if}{#if e.v !== null}<span class="vt">v{e.v}</span>{" "}{/if}<b>{e.who}</b>{" "}{e.verb}</li>{/each}
      </ul>
    {/if}
    {#if !fold}{@render actions()}{/if}
    {#if !readOnly && !noReply}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
    <form class="reply" onclick={e => e.stopPropagation()} onsubmit={e => e.preventDefault()}>
      <input aria-label="Reply" placeholder="Reply, or @name someone" bind:value={reply} onkeydown={replyKey} oninput={() => onReplyText?.(t, reply)} />
      <button type="button" onclick={e => { hint = guardedAction(e, "reply", send); }}>Reply</button>
    </form>
    {/if}
    {#if fold}{@render actions()}{/if}
    <!-- Said when a key asked for an action on a trail the page may have steered (`keyboardTrail`), else why a reply did not post. -->
    <p class="act-hint" class:act-failed={!hint && !!replyErr} role="status">{hint ?? replyErr ?? ""}</p>
    </div>
  {/if}
  {#if !open && tools}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="actions" onclick={e => e.stopPropagation()}>{@render tools(t)}</div>
  {/if}
</article>

{#snippet chip()}{#if tag}<span class={["link-tag", tag.unlinked && "unlinked"]} title={tag.title}>{tag.label}</span>{/if}{#if owner}<span class="owner-chip" title={`${owner.name ?? "agent"}, ${mine ? "your agent" : `${whose(owner.person_name ?? "")} agent`}`}><span class="on">{owner.name}</span>{#if !mine}<span class="op">{` · ${midName(owner.person_name ?? "")}`}</span>{/if}</span>{/if}{/snippet}

{#snippet retryButton()}{#if retryFailed?.on === t}<span class="retry-err" role="status">{retryFailed.text}</span>{/if}<button type="button" class="retry" disabled={retrying} onclick={e => { e.stopPropagation(); void retry(); }}>{retrying ? "Retrying…" : "Retry"}</button>{/snippet}

{#snippet actions()}
  <!-- Only stops a click on these controls from also selecting the card. -->
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="actions" onclick={e => e.stopPropagation()}>
    {#if readOnly}{:else if t.status === "open"}
      <button onclick={e => { hint = guardedAction(e, "resolve", () => onResolve(t)); }}>Resolve</button>
      {#if (!t.sent_to_agent || stranded) && !noSend}{#if sendButton}{@render sendButton(guardSend)}{:else}<button class="primary" onclick={e => { guardSend(e, () => onSend(t)); }}>Send to {agent}</button>{/if}{/if}
    {:else}
      <button onclick={e => { hint = guardedAction(e, "reopen", () => onResolve(t)); }}>Reopen</button>
    {/if}
    {@render tools?.(t)}
  </div>
{/snippet}

<!-- A card's styles (spec §8, "Thread sidebar") travel with it (injected on
     mount): the shell's lazy sidebar chunk and the side panel's lists. -->
<style>
  :global {
    .thread-card { background: var(--card); border: 1px solid var(--border); border-radius: var(--radius); padding: 11px 12px 10px; margin-bottom: 10px; cursor: pointer; transition: border-color var(--t), box-shadow var(--t); }
    .thread-card:hover { border-color: var(--border-hover); }
    .thread-q-slot:empty { display: none; }
    .thread-card.selected { border-color: var(--border-strong); box-shadow: var(--elev); }
    .thread-card.far:not(.folded) { cursor: auto; }
    .thread-card header { display: flex; align-items: center; gap: 8px; margin-bottom: 8px; min-width: 0; }
    .thread-card .card-head { display: flex; gap: 8px; align-items: center; width: 100%; min-width: 0; min-height: 0; background: none; border: 0; padding: 0; color: var(--muted); text-align: left; font: 400 12.5px var(--font); }
    .thread-card .card-head:not(:disabled):hover { background-color: transparent; }
    /* The agent's name gives way; its person stays whole (phones have no hover). */
    .thread-card .owner-chip { display: inline-flex; flex: 0 1 auto; max-width: 55%; min-width: 0; overflow: hidden; white-space: nowrap; padding: 0 7px; border-radius: 999px; font: 600 11.5px/18px var(--font); color: var(--agent-ink); background: var(--accent-tint); }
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
    .msg .body { margin: 0; font-size: 13.5px; line-height: 1.55; overflow-wrap: anywhere; }
    .msg.you { border-left: 2px solid var(--you); padding: 1px 0 1px 10px; }
    .msg.agent { border-right: 2px solid var(--agent); padding: 1px 10px 1px 0; margin-left: 26px; text-align: right; }
    .msg.agent .author { color: var(--agent-ink); }
    .msg .author .agent-name { min-height: 0; padding: 0; border: 0; background: none; color: inherit; font: inherit; cursor: pointer; text-align: left; }
    .msg .author .agent-name:not(:disabled):hover { background: none; text-decoration: underline; text-underline-offset: 2px; }
    .thread-card .owner-chip { cursor: pointer; }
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
    .hist .ev.agent .vt { background: var(--accent-tint); color: var(--agent-ink); }
    .thread-card .actions { display: flex; flex-wrap: wrap; gap: 6px; justify-content: flex-end; margin-top: 8px; }
    .thread-card .actions button.primary { background: var(--accent); color: var(--on-accent); border-color: var(--accent); }
    .thread-card .actions button.primary:not(:disabled):hover { background: var(--accent-hover); border-color: var(--accent-hover); }
    .reply { display: flex; gap: 6px; margin-top: 8px; }
    .reply input { flex: 1; min-width: 0; }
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
