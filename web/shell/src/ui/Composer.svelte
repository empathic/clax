<script lang="ts">
  // The composer for `draft`; `onText` hears the typed text on every input,
  // and "" when it closes; `onFocused` hears that its textarea took focus as
  // it opened. `send`: the primary button is the app's Send (its `onSubmit`
  // posts and sends to the agent) rather than Post comment. `onDropped`
  // hears that a post queued behind the screenshot was cancelled (an edit,
  // or a move to another anchor), so an owner waiting on it can say so.
  import { onDestroy, untrack } from "svelte";
  import { type Anchor, INDEX_FILE } from "../../../bridge/src/protocol";
  import { type Draft, composerQuote, isSubmitKey, submitKeysLabel } from "../view/composer-model";
  import { nextFrame } from "../view/after-paint";
  import { guardedAction } from "../view/trail";
  import { type Mentionable, findMentions } from "../view/mention-model";
  import { newComment } from "../view/route-model";
  import MentionBox from "./MentionBox.svelte";
  import RouteLine from "./RouteLine.svelte";

  // `inline`: a failed post says why in the composer's own status line, in
  // the words `inline` gives for its error. `who`: who an @ can name here
  // (view/mention-model.ts `mentionables`); mentions are highlighted as
  // typed, `@` opens a list of them, and the line beside the button says who
  // will hear of the comment, as the daemon routes a new thread.
  type Props = { draft: Draft; onCancel(): void; onSubmit(body: string): Promise<void>; onText?(text: string): void; onFocused?(): void; onDropped?(): void; send?: boolean; inline?(e: unknown): string; who?: readonly Mentionable[]; onWant?(): void };
  let { draft, onCancel, onSubmit, onText, onFocused, onDropped, send, inline, who = [], onWant }: Props = $props();
  const uid = $props.id();
  let body = $state("");
  let busy = $state(false);
  // A composer the page opened posts only on a pointer's click
  // (`guardedAction`); `hint` says so when a key asked.
  let hint: string | null = $state(null);
  const guard = (e: Event, act: () => void) => { hint = guardedAction(e, "post", act, !!draft.byPage); return hint === null; };
  let clipUrl = $state<string | null>(null);
  $effect(() => {
    const clip = draft.clip;
    if (!clip) { clipUrl = null; return; }
    const u = URL.createObjectURL(clip);
    clipUrl = u;
    return () => URL.revokeObjectURL(u);
  });
  // The composer is keyed by its pick: closing it tells the owner the text is gone.
  onDestroy(() => onText?.(""));

  let textarea: HTMLTextAreaElement | undefined;
  // The viewer types at once: focus moves from the page to the textarea as
  // the composer is first rendered, before the next paint (a script focus,
  // not the viewer's input to the shell), so the hand-off from the page is as
  // short as it can be; then the owner hears it.
  const focus = (el: HTMLTextAreaElement) => {
    textarea = el;
    el.focus();
    untrack(() => onFocused?.());
    grow(el);
  };

  const said = $derived(newComment(body, findMentions(body, who)));
  // The box grows with its text, from its three rows.
  const grow = (el: HTMLTextAreaElement) => {
    $effect(() => { void body; el.style.height = "auto"; el.style.height = `${el.scrollHeight}px`; });
  };
  const canPost = $derived(!busy && !!body.trim() && !draft.capturing);
  // Set before the first await, so a second Post or shortcut in the same
  // turn cannot post twice.
  let posting = false;
  // Why the last post failed, said in the status line with `inline`.
  let failed: string | null = $state(null);
  async function post() {
    if (!canPost || posting) return;
    posting = true;
    busy = true;
    failed = null;
    // `onSubmit` rethrows a failure, which the stage's notice banner shows
    // or, with `inline`, the composer's own status line; the draft stays so
    // the viewer can retry.
    try { await onSubmit(body); } catch (e) { posting = false; busy = false; if (inline) failed = inline(e); }
  }

  // Post (a click, Enter on it, or the shortcut) while the screenshot is
  // still being taken posts once it is in (or the wait for it ends): the
  // composer opens at the pick, so a viewer who types at once can post before
  // then. It posts the text the textarea showed when it was asked, on the
  // anchor shown then: an edit after it, or a move of the composer to
  // another anchor (a page's area), cancels it, and the viewer posts again.
  let queued = $state(false);
  let queuedFor: Anchor | null = null;
  $effect(() => {
    const { anchor, capturing } = draft;
    if (!queued) return;
    untrack(() => {
      // Only on the anchor shown when it was asked.
      if (queuedFor !== anchor) { drop(); return; }
      if (capturing) return;
      queued = false;
      // And only with the text shown then.
      if (textarea?.value === body) void post();
    });
  });
  /** Cancels the queued post, and says so. */
  function drop() {
    if (!queued) return;
    queued = false;
    onDropped?.();
  }
  /** Posts now, or once the screenshot is in. */
  function request() {
    if (!draft.capturing) { void post(); return; }
    if (busy || !body.trim()) return;
    queuedFor = draft.anchor;
    queued = true;
  }
  // The status line is a live region: one inserted with its text already in
  // it is not announced, so it opens blank (a no-break space keeps its line)
  // and takes its text once the frame after the composer's first paint has
  // run, when screen readers know the region; later changes are announced.
  let spoken = $state(false);
  $effect(() => {
    let second = () => {};
    const first = nextFrame(() => { second = nextFrame(() => { spoken = true; }); });
    return () => { first(); second(); };
  });
  const status = $derived(!spoken ? "\u00a0" : draft.capturing
    ? queued ? "Posting once the screenshot is taken…" : "Taking the screenshot…"
    : `No screenshot${draft.clipError ? `: ${draft.clipError}` : ""}`);
</script>

<form class="composer" onsubmit={e => { e.preventDefault(); request(); }}>
  <p class="composer-quote">{composerQuote(draft)}</p>
  {#if draft.anchor.file !== INDEX_FILE}<p class="file-label muted small">on {draft.anchor.file}</p>{/if}
  {#if clipUrl}
    <img class="clip" src={clipUrl} alt="Screenshot of the selected region" />
  {:else}
    <p class="muted small" id={`${uid}-status`} role="status">{status}</p>
  {/if}
  <MentionBox bind:value={body} {who} onwant={onWant} label="Comment" rows={3} placeholder="Comment… @agent sends it to an agent" attach={focus}
    oninput={e => { const v = (e.target as HTMLTextAreaElement).value; drop(); body = v; onText?.(v); }}
    onkeydown={e => {
      if (e.key === "Escape") onCancel();
      else if (isSubmitKey(e)) {
        e.preventDefault();
        guard(e, request);
      }
    }} />
  <div class="actions">
    <RouteLine r={said.route} id={`${uid}-route`} />
    <span class="btns">
    <button type="button" onclick={onCancel}>Cancel</button>
    <!-- While the screenshot is taken, Post stays focusable (Tab order does
         not change) and waits: pressing it queues the post, which the status
         line it is described by announces. -->
    <button type="submit" class="primary" onclick={e => { if (!guard(e, () => {})) e.preventDefault(); }} title={draft.capturing ? "Posts once the screenshot is taken" : `${send ? "Send" : said.label} (${submitKeysLabel()})`} disabled={busy || !body.trim()}
      aria-disabled={draft.capturing ? "true" : undefined} aria-describedby={draft.capturing && !clipUrl ? `${uid}-status ${uid}-route` : `${uid}-route`}>{send ? "Send" : said.label}</button>
    </span>
  </div>
  <p class="act-hint" class:act-failed={!hint && !!failed} role="status">{hint ?? failed ?? ""}</p>
</form>

<style>
  :global {
    .composer .ta { margin: 0; border: 1px solid var(--border-hover); border-radius: var(--radius-sm); background: var(--card); }
    .composer .ta:focus-within { border-color: var(--you); }
    .composer .ta textarea, .composer .ta .ta-bk { margin: 0; padding: 8px 10px; font: 400 13.5px/1.5 var(--font); white-space: pre-wrap; overflow-wrap: anywhere; border: 0; width: 100%; box-sizing: border-box; letter-spacing: normal; }
    .composer .ta textarea { position: relative; display: block; resize: none; background: transparent; color: var(--fg); min-height: calc(3 * 1.5em + 16px); outline: none; overflow: hidden; box-shadow: none; }
    .composer .mm { margin-top: 4px; border: 1px solid var(--border); border-radius: var(--radius-sm); background: var(--raised); }
    /* Who hears of it, then Cancel and the button. When they do not fit whole on one line, the buttons wrap under the route line (flex-wrap breaks on each item's whole width) and keep their labels; only a label wider than the box ends in an ellipsis, its whole text in its title. */
    .composer .actions { flex-wrap: wrap; align-items: center; }
    .composer .actions > span.route { flex: 1 1 auto; min-width: 0; }
    .composer .actions .btns { display: flex; gap: 6px; flex: 0 1 auto; min-width: 0; max-width: 100%; margin-left: auto; }
    .composer .actions .btns > button { flex: none; }
    /* A block, so its text ends in an ellipsis (a centred flex button clips both ends). */
    .composer .actions .btns > button.primary { display: block; flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; }
  }
</style>
