<svelte:options css="injected" />

<script lang="ts" module>
  /** The threads of other pages open in place, by ID (IDs are unique across artifacts). */
  let unfolded: string[] = $state([]);
  import { replyDrafts } from "./reply-drafts";
  /** With the views, the reply drafts left unsent in cards that went, by
   * thread ID, for the page's life; given back to the thread's next card
   * (a pin card's too: `replyDrafts`). */
  const drafts = replyDrafts;
</script>

<script lang="ts">
  // Open threads: those on the page shown and found (numbered like the pins),
  // then those on other pages of the version (labelled "on <file>"). Below,
  // collapsed into a tail: open threads on the page shown and not found, or on
  // a page the version does not hold (Detached); then resolved threads.
  import type { Snippet } from "svelte";
  import type { AnchorResult } from "../../../bridge/src/protocol";
  import type { ListedAgent, Participants, Version } from "../api";
  import type { Decided } from "../view/changelog-model";
  import type { PinsSwitch } from "../view/pins-model";
  import type { SidebarView } from "./sidebar-view.svelte";
  import type { WholeHost } from "../view/whole-comment";
  import { relativeTime } from "../format";
  import { type Thread, type Viewer, resolvedByLabel } from "../threads";
  import { type Selection, selectable, sendLabel, unsent, unsentLabel } from "../view/batch-model";
  import { guardedAction, keyboardTrail } from "../view/trail";
  import { agentName, historyOf, isOutdated } from "../view/history-model";
  import { needsTicking, pageLabel, sidebarSections } from "../view/sidebar-model";
  import { type Working, agentNames, agentShown, newestFirst, stripText, threadAgent, threadMarker } from "../view/working-model";
  import { sendsFor } from "../view/send-menu";
  import { mentionables } from "../view/mention-model";
  import { tick } from "svelte";
  import SendButton from "./SendButton.svelte";
  import ThreadCard from "./ThreadCard.svelte";
  import type AddressedGroupT from "./AddressedGroup.svelte";
  import type NewCommentT from "./NewComment.svelte";
  import type SelectionBarT from "./SelectionBar.svelte";
  import type SidebarViewsT from "./SidebarViews.svelte";
  import type WorkingStripT from "./WorkingStrip.svelte";
  import { ticker } from "./ticker.svelte";

  type Props = {
    threads: Thread[];
    resolved: Record<string, AnchorResult>;
    /** Fixed clock for tests; without it the sidebar ticks each second while a label shows elapsed time, else every 30 s. */
    now?: Date;
    selected: string | null;
    /** The thread this viewer just posted with the drawer open: its row and card say New; `onFresh` hears the viewer act on its row. */
    fresh?: string | null; onFresh?(): void;
    onSelect(t: Thread): void;
    /** Sends `t`: to the agent `to` names, to any agent with `to` null, or, without `to`, to the sidebar's target. */
    onSend(t: Thread, to?: string | null): void;
    onResolve(t: Thread): void;
    /** Puts a thread a card resolved back as it was, `before` (the resolve's Undo); without it, the card reopens it with `onResolve`. */
    onUndo?(before: Thread): void;
    /** Posts a reply; a promise it answers rejects when the post failed, and the box keeps the text. */
    onReply(t: Thread, body: string): void | Promise<unknown>;
    /** Hears the thread whose card the pointer is over, and null when it leaves. */
    onHover?(t: Thread | null): void;
    /** This viewer, to show its own name on threads it resolved. */
    me?: Viewer | null;
    /** The page the frame shows (the index by default; null when the frame shows
     * a document that did not greet); threads on other pages are labelled with theirs. */
    file?: string | null;
    /** Whether the shown version holds a page; a thread on a page it lacks is detached. */
    holds?: (file: string) => boolean;
    /** The artifact's versions, which tag each event in a thread's history. */
    versions: Version[];
    /** The version shown, against which a thread may be outdated. */
    shown: number;
    /** The publishing agent's name. */
    agent: string;
    /** Who is working on the artifact now. */
    working?: Working[];
    /** The artifact's agents, which name the working ones. */
    agents?: Participants["agents"];
    /** The artifact's people, whom a reply can @mention. */
    people?: Participants["people"];
    /** The live agents an `@name` reaches, those not on the artifact
     * included (`ViewState.reach`); null until `onWant` asked for them. */
    reach?: ListedAgent[] | null;
    /** A reply box took the focus or an `@` was typed in it. */
    onWant?(): void;
    /** Comment mode is on: the working strip leaves its haiku out. */
    commenting?: boolean;
    /** The open threads the viewer is in. */
    mine?: string[];
    /** This load's changelog: its threads lead the sidebar as "Addressed in vN". */
    decided?: Decided | null;
    /** A card has been looked at (decided: Q4). */
    onSeen?(t: Thread): void;
    /** The threads ticked for a batch send (spec §8); open cards get a box when `onToggle` is given. */
    selection?: Selection;
    /** The note the selection bar sends with the batch, and whether a batch send is in flight. */
    batchNote?: string;
    batchBusy?: boolean;
    /** The agent handle every Send goes to; null sends without one. */
    sendTo?: string | null;
    /** Ticks or unticks `t`; `order` is the cards' order here, for a Shift range. */
    onToggle?(t: Thread, shift: boolean, order: string[]): void;
    onClear?(): void;
    onNote?(v: string): void;
    onSendSelection?(): void;
    onSendUnsent?(): void;
    /** The agent picker chose `handle`. */
    onChoose?(handle: string): void;
    /** The pins' numbers, when `threads` is a filtered part of the threads they were counted over. */
    numbers?: Map<string, number>;
    /** Fetches a thread's clip, for a host that cannot load `clip_url` itself (the side panel). */
    clip?(t: Thread): Promise<string | null>;
    /** The questions about the page, at the top, above the threads. Without
     * it, the sidebar holds an empty `.questions-slot` there and, once
     * mounted, dispatches `clax-questions-slot` from it (bubbling), for the
     * question module to fill. */
    questions?: Snippet;
    /** The New comment box at the top: a comment on the whole artifact, on
     * `version`, posted through `host` (the artifact view's controller).
     * Without it the panel has no box (the extension's side panel). */
    compose?: { version: number; host: WholeHost };
    /** Rendered in place of `compose` when commenting is gated on sign-in or a guest name. */
    gatePrompt?: Snippet;
    /** Read-only (a spectator, beyond the live seats): the cards show no
     * reply, resolve or send, and nothing is ticked or sent. */
    readOnly?: boolean;
    /** Why no one may comment here now, or `true` to hide reply boxes when
     * `gatePrompt` already explains why. */
    noReply?: string | boolean;
    /** The viewer may not resolve or reopen threads here. */
    noResolve?: boolean;
    /** The viewer may not send here now (the Comments switch is off and
     * it may not resolve): the cards show no Send, nothing is ticked, and
     * there is no Send unsent bar. */
    noSend?: boolean;
    /** The live layers: who is writing in each thread (null: a new comment)
     * now, rendered by the host, and where this viewer's typing goes.
     * Without it nothing live shows (the extension's side panel). */
    live?: { writers: Snippet<[string | null]>; onText(threadId: string | null, text: string): void };
    /** What goes above a thread's card, at the sidebar's clock: the shell
     * puts this viewer's approval card above a thread waiting for their
     * approval (spec 2026-10-08 §9.5); the extension's panel, nothing. */
    above?: Snippet<[Thread, Date]>;
    /** The view shown, its switch, and the side the timeline's band is on
     * (the sidebar's outer edge; right by default): with it, the sidebar
     * leads its list with the Timeline | Threads tabs, which load apart
     * (SidebarViews.svelte), and is named Activity, as the drawer is.
     * Without it (the extension's side panel), the thread list alone, named
     * Comment threads. */
    view?: { now: SidebarView; onChange(v: SidebarView): void; side?: "left" | "right"; pins?: PinsSwitch | null };
    /** The New comment box, the working strips, the Addressed group, the
     * views (with `view`) and the selection bar, already loaded (the
     * artifact view's sidebar chunk carries them), so the sidebar renders
     * them with the rest at once; without them each loads the first time
     * it shows (the extension's side panel). */
    parts?: { NewComment: typeof NewCommentT; WorkingStrip: typeof WorkingStripT; AddressedGroup: typeof AddressedGroupT; SidebarViews?: typeof SidebarViewsT; SelectionBar?: typeof SelectionBarT };
  };
  let p: Props = $props();
  const noReplyText = $derived(typeof p.noReply === "string" ? p.noReply : "");
  // Each second while a waiting label counts; otherwise often enough for "N min ago".
  const clock = ticker(() => needsTicking(p.threads) || !!p.working?.length, () => p.now, 30_000);
  const s = $derived(sidebarSections(p.threads, p.resolved, p.file, p.holds));
  // The group holds this load's decision, open or resolved since (decided: Q4).
  const group = $derived(p.decided ? p.threads.filter(t => p.decided!.ids.includes(t.id)) : []);
  const rest = (list: Thread[]) => (group.length ? list.filter(t => !p.decided!.ids.includes(t.id)) : list);
  const open = $derived(rest(s.open));
  const detached = $derived(rest(s.detached));
  const resolvedRest = $derived(rest(s.resolved));
  const agentsByHandle = $derived(agentNames(p.working ?? [], p.agents ?? []));
  const names = (t: Thread) => (by: string) => by.startsWith("agent:") ? agentShown(agentName(by.slice(6)), by.slice(6)) : resolvedByLabel(by, p.me, t.resolved_by_name);
  // A collapsed group opens when the selected card newly enters it (a new
  // selection, or the selected card moving there), or when the card the
  // viewer just resolved arrives there within RESOLVE_OPEN_MS. A group the
  // viewer collapsed stays collapsed while the same card stays in it.
  const RESOLVE_OPEN_MS = 5000;
  let detachedOpen = $state(false);
  let resolvedOpen = $state(false);
  let justResolved: { id: string; until: number } | null = null;
  const openedFor = { detached: null as string | null, resolved: null as string | null };
  const has = (list: Thread[], id: string | null) => !!id && list.some(t => t.id === id);
  $effect(() => {
    const sel = p.selected;
    if (has(detached, sel)) { if (openedFor.detached !== sel) { detachedOpen = true; openedFor.detached = sel; } } else openedFor.detached = null;
    if (has(resolvedRest, sel)) { if (openedFor.resolved !== sel) { resolvedOpen = true; openedFor.resolved = sel; } } else openedFor.resolved = null;
    if (justResolved && has(resolvedRest, justResolved.id)) {
      if (Date.now() <= justResolved.until) resolvedOpen = true;
      justResolved = null;
    }
  });
  // The thread's people who approve a send to their agent first; for the selection, any of its threads'.
  const me = $derived(p.me ? p.me.public_id : undefined);
  // Whose agents a Send takes as this viewer's: a LAN viewer's go to the owner's (`sendsFor`).
  const own = $derived(sendsFor(p.agents ?? [], p.me));
  // Who approves first is asked only by a browser that may learn it (the
  // owner's, a connected person's: spec 2026-10-08 §18): its artifact.
  const asks = $derived(p.me?.owner || p.me?.person ? p.threads[0]?.artifact_id : undefined);
  // Every Send names the same agent: the target's name, with its person
  // when it is another's (spec 2026-10-08 §11); with no target while
  // agents are live (only other people's), Send opens the menu ("Send
  // to …"); with none live, the publishing agent's name.
  const chosen = $derived(p.agents?.find(a => a.handle === p.sendTo));
  const pick = $derived(!chosen && !!p.agents?.some(a => a.live));
  // Another Clax's agent's name already says whose Clax it relays from.
  const theirs = $derived(!!chosen?.person && !chosen.via && (own === undefined ? !chosen.person.owner : chosen.person.public_id !== own));
  // Agents read as @name here as everywhere (agentShown).
  const agentAt = $derived(agentShown(p.agent));
  const target = $derived(chosen ? `${agentShown(agentsByHandle.get(chosen.handle) ?? chosen.handle)}${theirs ? ` (${chosen.person!.name}'s)` : ""}` : pick ? "…" : agentAt);
  const ticked = $derived(new Set(p.selection?.ids ?? []));
  // Who a reply's `@` can name, and where a card's Send can go.
  const who = $derived(mentionables(p.agents ?? [], p.people, { me: p.me?.public_id, owner: !!p.me?.owner, reach: p.reach, working: new Set((p.working ?? []).map(w => w.agent)) }));
  const dests = $derived({ agents: p.agents ?? [], target: p.sendTo ?? null, names: agentsByHandle, me, own, aid: asks, onChoose: p.onChoose });
  // The cards in the order shown, for a Shift range: the Addressed group,
  // Open, then Detached (the timeline gives its own).
  const order = $derived([...group, ...open, ...detached].filter(t => selectable(t, false)).map(t => t.id));
  const unsentCount = $derived(unsent(p.threads).length);
  let unsentHint: string | null = $state(null);
  $effect(() => keyboardTrail.onClear(() => { unsentHint = null; }));
  // A card resolved or reopened from inside it moves to another group, where
  // it is a new card: focus follows it to its head once its status changed,
  // within RESOLVE_OPEN_MS of the press.
  let refocus: { id: string; status: string; until: number } | null = $state(null);
  let aside: HTMLElement | undefined = $state();
  const resolve = (t: Thread) => {
    if (t.status === "open") justResolved = { id: t.id, until: Date.now() + RESOLVE_OPEN_MS };
    if (document.activeElement?.closest(".thread-card")?.getAttribute("data-thread") === t.id) refocus = { id: t.id, status: t.status, until: Date.now() + RESOLVE_OPEN_MS };
    p.onResolve(t);
  };
  $effect(() => {
    const r = refocus;
    const t = r && p.threads.find(x => x.id === r.id);
    if (!r || (t && t.status === r.status)) return;
    refocus = null;
    // Only soon after the press (a failed one changes nothing, and a change
    // by someone else later must not take focus), and only while focus went
    // nowhere else: the old card took it with it.
    const lost = !document.activeElement || document.activeElement === document.body;
    if (t && lost && Date.now() <= r.until) void tick().then(() => [...(aside?.querySelectorAll<HTMLElement>(".thread-card") ?? [])].find(c => c.dataset.thread === t.id)?.querySelector<HTMLElement>(".card-head")?.focus());
  });
  // A thread on another page the version holds folds to its summary and opens
  // in place, so it is read and answered without leaving this page; "Go to
  // page" opens its page (`onSelect`). Any number may be open at once, kept
  // by thread ID (`unfolded`, for the page's life) through every change of
  // the list and while the sidebar is closed.
  const far = (t: Thread) => t.anchor.file !== s.file && (p.holds?.(t.anchor.file) ?? true);
  const foldOf = (t: Thread) => far(t)
    ? { open: unfolded.includes(t.id), onToggle: (o: boolean) => { unfolded = o ? [...unfolded, t.id] : unfolded.filter(x => x !== t.id); } }
    : undefined;
  // With the views (`view`), a reply's draft outlives its card: a switch
  // of view, a move to another group, a closed sidebar. A card reports its
  // text as typed, "" once posted (`onReply` drops the draft once the post
  // went through, and keeps it when it failed), and "" when it goes, its
  // box already out of the document: a draft is dropped on "" only while
  // the thread's box is here and empty, as the viewer emptied it. Who else
  // sees it typed is the live layers' alone.
  const replyBox = (id: string) => [...(aside?.querySelectorAll<HTMLElement>(".thread-card") ?? [])].find(c => c.dataset.thread === id)?.querySelector<HTMLTextAreaElement>('textarea[aria-label="Reply"]');
  const replyText = (t: Thread, text: string) => {
    if (p.view) {
      if (text.trim()) drafts.set(t.id, text);
      else if (replyBox(t.id)?.value.trim() === "") drafts.delete(t.id);
    }
    p.live?.onText(t.id, text);
  };
  const replied = (t: Thread, body: string) => {
    const r = p.onReply(t, body);
    if (!(r instanceof Promise)) { drafts.delete(t.id); return; }
    return r.then(() => { drafts.delete(t.id); });
  };
  // The question module (loaded apart, owner only) fills the slot: it hears
  // where the slot is now, each time the sidebar mounts.
  $effect(() => {
    if (!p.questions) document.querySelector(".sidebar > .questions-slot")?.dispatchEvent(new CustomEvent("clax-questions-slot", { bubbles: true }));
  });
</script>

{#snippet go(t: Thread)}
  <button type="button" class="ghost go-page" aria-label={`Go to page ${pageLabel(t.anchor.file)}`} onclick={() => p.onSelect(t)}>Go to page ↗</button>
{/snippet}

<!-- A thread's card. Under a timeline row (`row`: the Shift-range order
     there, and the row's close) a thread of another page is unfolded, the
     row being its fold: folding the card closes the row. -->
{#snippet card(t: Thread, row?: { order: string[]; close(): void })}
    <ThreadCard {t} n={(p.numbers ?? s.numbers).get(t.id)} now={clock.now} me={p.me} selected={p.selected} file={s.file} fresh={!row && p.fresh === t.id}
      history={historyOf(t, p.versions, names(t), { working: t.status === "open" ? threadAgent(p.working ?? [], t.id, agentsByHandle) : null, agents: agentsByHandle })}
      marker={t.status === "open" ? threadMarker(p.working ?? [], t.id, agentsByHandle) : null} outdated={isOutdated(t, p.resolved[t.id], p.shown)} agent={p.agent} {who} onWant={p.onWant} dests={p.readOnly ? undefined : dests} when={relativeTime(t.created_at, clock.now)}
      versions={p.versions} onSeen={p.onSeen} fold={row ? far(t) ? { open: true, onToggle: o => { if (!o) row.close(); } } : undefined : foldOf(t)} clip={p.clip} tools={far(t) ? go : undefined}
      checked={ticked.has(t.id)} onToggle={p.onToggle && !p.readOnly && !p.noSend && selectable(t, false) ? (x, shift) => p.onToggle?.(x, shift, row?.order ?? order) : undefined} readOnly={p.readOnly} noReply={!!p.noReply} noResolve={p.noResolve} noSend={p.noSend}
      writers={p.live?.writers} onReplyText={p.live || p.view ? replyText : undefined} draft={p.view ? drafts.get(t.id) : undefined}
      onSelect={p.onSelect} onSend={p.onSend} onResolve={resolve} onUndo={p.onUndo} onReply={p.view ? replied : p.onReply} onHover={p.onHover} />
{/snippet}

{#snippet cards(list: Thread[])}
  {#each list as t (t.id)}
    {@render p.above?.(t, clock.now)}
    {@render card(t)}
  {/each}
{/snippet}

{#snippet empty()}<p class="muted small empty-open">{group.length ? "Nothing else open." : noReplyText ? noReplyText : p.readOnly || p.noReply || p.gatePrompt ? "Nothing open." : `Nothing open. Press C and click anything to comment on it${p.compose ? ", or use New comment for the whole artifact" : ""}.`}</p>{/snippet}

{#snippet sections()}
  {#if group.length && p.parts}
    <p.parts.AddressedGroup n={p.decided!.n} agent={agentAt} count={group.length}>{@render cards(group)}</p.parts.AddressedGroup>
  {:else if group.length}
    {#await import("./AddressedGroup.svelte") then { default: AddressedGroup }}
      <AddressedGroup n={p.decided!.n} agent={agentAt} count={group.length}>{@render cards(group)}</AddressedGroup>
    {/await}
  {/if}
  <section class="section-open">
    <h2 class="gh you"><span class="sw" aria-hidden="true"></span><span class="t">Open</span> <span class="c">{open.length}</span></h2>
    <!-- Why the cards have no reply box, where the empty list's line does not already say it. -->
    {#if noReplyText && (open.length || group.length)}<p class="muted small no-reply">{noReplyText}</p>{/if}
    {#if open.length === 0}{@render empty()}{:else}{@render cards(open)}{/if}
  </section>
  <div class="tail">
    <details class="section-detached" aria-label={`Detached ${detached.length}`} bind:open={detachedOpen}>
      <summary><h2 class="gh oth"><span class="sw" aria-hidden="true"></span><span class="t">Detached</span> <span class="c">{detached.length}</span></h2></summary>
      {@render cards(detached)}
    </details>
    <details class="section-resolved" aria-label={`Resolved ${resolvedRest.length}`} bind:open={resolvedOpen}>
      <summary><h2 class="gh set"><span class="sw" aria-hidden="true"></span><span class="t">Resolved</span> <span class="c">{resolvedRest.length}</span></h2></summary>
      {@render cards(resolvedRest)}
    </details>
  </div>
{/snippet}

{#snippet selbar(SelectionBar: typeof SelectionBarT)}
  <SelectionBar count={p.selection!.ids.length} note={p.batchNote ?? ""} busy={p.batchBusy ?? false}
    onNote={v => p.onNote?.(v)} onClear={() => p.onClear?.()} onSend={() => p.onSendSelection?.()}>
    {#snippet send(go: (e: Event) => void)}
      <SendButton label={sendLabel(p.selection!.ids.length, target)} agents={p.agents ?? []} names={agentsByHandle} target={p.sendTo ?? null} {me} {own} aid={asks} threads={p.selection!.ids}
        disabled={p.batchBusy} onSend={go} onChoose={h => p.onChoose?.(h)} />
    {/snippet}
  </SelectionBar>
{/snippet}

{#snippet views(SidebarViews: typeof SidebarViewsT)}
  <SidebarViews view={p.view!} names={agentsByHandle} threads={p.threads} versions={p.versions} working={p.working} me={p.me} now={clock.now} selected={p.selected}
    numbers={p.numbers ?? s.numbers} detached={s.detached} fresh={p.fresh ?? null} onFresh={p.onFresh} above={p.above} onSeen={p.onSeen} onSelect={p.onSelect} {card} {sections} {empty} note={noReplyText && p.threads.length ? noReplyText : ""} />
{/snippet}

<aside class="sidebar" aria-label={p.view ? "Activity" : "Comment threads"} bind:this={aside}>
  {#if p.questions}{@render p.questions()}{:else}<div class="questions-slot"></div>{/if}
  <!-- Who works on what, first under the questions for the viewer: the top of Activity says it whole. -->
  {#each newestFirst(p.working ?? []) as w (w.key)}
    {#if p.parts}
      <p.parts.WorkingStrip {w} text={stripText(w, agentsByHandle, s.numbers, new Set(p.mine ?? []))} commenting={p.commenting ?? false} who={agentShown(agentsByHandle.get(w.agent) ?? w.harness, w.harness)} />
    {:else}
      {#await import("./WorkingStrip.svelte") then { default: WorkingStrip }}
        <WorkingStrip {w} text={stripText(w, agentsByHandle, s.numbers, new Set(p.mine ?? []))} commenting={p.commenting ?? false} who={agentShown(agentsByHandle.get(w.agent) ?? w.harness, w.harness)} />
      {/await}
    {/if}
  {/each}
  <!-- Below the questions for the viewer, above every thread. -->
  {#if p.compose}
    {@const c = p.compose}
    {#if p.parts}
      <p.parts.NewComment version={c.version} host={c.host} onText={p.live ? text => p.live!.onText(null, text) : undefined} />
    {:else}
      {#await import("./NewComment.svelte") then { default: NewComment }}
        <NewComment version={c.version} host={c.host} onText={p.live ? text => p.live!.onText(null, text) : undefined} />
      {/await}
    {/if}
  {:else if p.gatePrompt}
    {@render p.gatePrompt()}
  {/if}
  <!-- New comments others are writing, on a spot or the whole artifact. -->
  {#if p.live}<div class="new-writers">{@render p.live.writers(null)}</div>{/if}
  {#if unsentCount && p.onSendUnsent && !p.readOnly && !p.noSend && pick}
    <!-- No target yet: the bar opens the Send menu to choose one. -->
    <div class="send-unsent pick"><SendButton label={unsentLabel(unsentCount, target)} agents={p.agents ?? []} names={agentsByHandle} target={null} {me} {own} aid={asks}
      threads={p.threads.filter(t => t.status === "open" && !t.sent_to_agent).map(t => t.id)} onSend={() => {}} onChoose={h => p.onChoose?.(h)} /></div>
  {:else if unsentCount && p.onSendUnsent && !p.readOnly && !p.noSend}
    <button type="button" class="primary send-unsent" data-shell-control="send" disabled={p.batchBusy}
      onclick={e => { unsentHint = guardedAction(e, "send", () => p.onSendUnsent?.()); }}>{unsentLabel(unsentCount, target)}</button>
    <p class="act-hint" role="status">{unsentHint ?? ""}</p>
  {/if}
  {#if p.selection?.ids.length}
    {#if p.parts?.SelectionBar}{@render selbar(p.parts.SelectionBar)}{:else}
      {#await import("./SelectionBar.svelte") then { default: SelectionBar }}{@render selbar(SelectionBar)}{/await}
    {/if}
  {/if}
  <!-- The tabs and the timeline load apart: the extension's side panel, which passes no view, carries none of them. -->
  {#if p.view && p.parts?.SidebarViews}{@render views(p.parts.SidebarViews)}
  {:else if p.view}
    {#await import("./SidebarViews.svelte") then { default: SidebarViews }}{@render views(SidebarViews)}{/await}
  {:else}{@render sections()}{/if}
</aside>

<!-- The sidebar's styles (spec §8, "Thread sidebar") travel with its lazy
     chunk (injected on mount), so the artifact entry's eager CSS does not
     carry them. The sidebar's box and the thread number's rule are the theme's: the
     box holds the sidebar's width before this chunk loads, and the number is
     shared with the pins. -->
<style>
  :global {
    .gh { display: flex; align-items: center; gap: 8px; margin: 6px 2px 8px; font: 600 14px/1.2 var(--font); list-style: none; cursor: default; }
    .sidebar > .questions-slot { display: contents; }
    .tail summary { list-style: none; cursor: pointer; }
    .tail summary::-webkit-details-marker { display: none; }
    summary .gh { font-size: 13px; color: var(--muted); cursor: pointer; }
    .gh .t { flex: 1; } .gh .c { font: 400 12px var(--mono); color: var(--muted); font-variant-numeric: tabular-nums; }
    .gh .sw { width: 6px; height: 14px; flex: none; }
    .gh.you .sw { border-radius: 0 8px 8px 0; background: var(--you); }
    .gh.ag .sw { border-radius: 8px 0 0 8px; background: var(--agent); } .gh.ag .t { color: var(--agent-ink); }
    .gh.oth .sw { border-radius: 0 8px 8px 0; box-shadow: inset 0 0 0 1.5px var(--you); }
    .gh.set .sw { border-radius: 50%; width: 10px; height: 10px; background: var(--border-strong); }
    .tail { margin-top: 6px; border-top: 1px solid var(--border); padding-top: 8px; }
    /* Batch send (spec §8): Send every unsent thread. */
    button.primary.send-unsent { background: var(--accent); color: var(--on-accent); border-color: var(--accent); }
    button.primary.send-unsent:not(:disabled):hover { background: var(--accent-hover); border-color: var(--accent-hover); }
    .send-unsent { width: 100%; margin-bottom: 4px; }
    .send-unsent.pick { display: flex; } .send-unsent.pick .send, .send-unsent.pick .send > button:first-child { flex: 1; }
    .gate-prompt { display: flex; flex-direction: column; gap: 8px; margin: 0 0 10px; padding: 10px 12px; border: 1px solid var(--border); border-radius: var(--radius); background: var(--card); font-size: 13px; }
    .gate-prompt p { margin: 0; color: var(--fg); line-height: 1.45; }
    .gate-prompt a.gate-signin { align-self: flex-start; display: inline-flex; align-items: center; padding: 6px 12px; border-radius: var(--radius-sm); background: var(--fg); color: var(--bg); font-weight: 600; font-size: 13px; text-decoration: none; }
    .gate-prompt a.gate-signin:hover { opacity: .9; }
    .gate-prompt .viewer-name { width: 100%; box-sizing: border-box; }
    @media (max-width: 700px) { .send-unsent { min-height: 40px; } }
  }
</style>
