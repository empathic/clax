<svelte:options css="injected" />

<script lang="ts">
  // A comment box that reads @mentions as they are typed (view/mention-model.ts):
  // each mention that does something is highlighted in place (an agent or
  // `@agent` in the agents' colour, a person in a neutral one), and typing
  // `@` opens a list under the box that says what an @ does and offers who
  // can be named: `@agent` first, then live agents, then people, filtered
  // as typed. ArrowDown and ArrowUp move through it, Enter or Tab picks,
  // Escape closes it (until the next @), a click picks. The textarea is the
  // list's combobox (`aria-activedescendant` names the option shown as
  // picked). Other keys go to `onkeydown`. `onwant` runs when the box takes
  // the focus or an `@` is typed: the view then loads who an `@` reaches
  // beyond the artifact (`ArtifactController.wantReach`).
  // The box grows with its text up to its cap (`max-height`, about eight
  // lines; less where a caller's styles say so), then scrolls inside, the
  // caret kept in view; the highlights behind the text scroll with it.
  import { type Mentionable, insertMention, mentionOptions, mentionQuery, segments } from "../view/mention-model";

  let { value = $bindable(""), who, label, placeholder, rows = 1, attach, onkeydown, oninput, onwant }: {
    value?: string; who: readonly Mentionable[]; label: string; placeholder?: string; rows?: number;
    /** Runs on the textarea as it mounts (focus). */
    attach?: (el: HTMLTextAreaElement) => void | (() => void);
    onkeydown?(e: KeyboardEvent): void; oninput?(e: Event): void; onwant?(): void;
  } = $props();
  const uid = $props.id();
  let box: HTMLTextAreaElement | undefined = $state();
  let caret = $state(0);
  let closedAt = $state<number | null>(null);
  let sel = $state(0);
  const q = $derived(mentionQuery(value, caret));
  const options = $derived(q ? mentionOptions(who, q.query) : []);
  const open = $derived(!!q && q.at !== closedAt && who.length > 0);
  const segs = $derived(segments(value, who));
  const at = () => { caret = box?.selectionStart ?? value.length; };
  $effect(() => { void q?.query; sel = 0; });
  // Away from any @, the next one opens the list again.
  $effect(() => { if (!q) closedAt = null; });
  function pick(o: Mentionable) {
    if (!q || !box) return;
    const r = insertMention(value, q.at, caret, o);
    value = r.text;
    box.value = r.text;
    box.focus();
    box.setSelectionRange(r.caret, r.caret);
    caret = r.caret;
    box.dispatchEvent(new Event("input", { bubbles: true }));
  }
  function key(e: KeyboardEvent) {
    if (open && !e.isComposing) {
      if ((e.key === "ArrowDown" || e.key === "ArrowUp") && options.length) { e.preventDefault(); sel = (sel + (e.key === "ArrowDown" ? 1 : -1) + options.length) % options.length; return; }
      if ((e.key === "Enter" || e.key === "Tab") && options.length && !e.shiftKey && !e.metaKey && !e.ctrlKey) { e.preventDefault(); e.stopPropagation(); pick(options[sel]); return; }
      if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); closedAt = q!.at; return; }
    }
    onkeydown?.(e);
  }
  const optId = (i: number) => `${uid}-o${i}`;
  // Grown to its text, as far as its cap; past it, it scrolls (`capped`
  // keeps the scrollbar's room in the box and in the highlights alike, so
  // their lines wrap the same). Measuring from `auto` would move the text,
  // so its scroll is kept, and the caret's line, which the browser brought
  // into view as the text changed, stays so.
  let bk: HTMLDivElement | undefined = $state();
  let capped = $state(false);
  const sync = () => { if (box && bk) bk.scrollTop = box.scrollTop; };
  const grow = (el: HTMLTextAreaElement) => {
    $effect(() => {
      void value;
      const top = el.scrollTop;
      el.style.height = "auto";
      const full = el.scrollHeight;
      el.style.height = `${full}px`;
      capped = full > el.clientHeight + 1;
      el.scrollTop = top;
      sync();
    });
  };
</script>

<div class={["ta", capped && "capped"]}>
  <div class="ta-bk" aria-hidden="true" bind:this={bk}>{#each segs as s, i (i)}{#if s.mention}<mark class={s.mention.kind === "person" ? "ps" : "ag"}>{s.text}</mark>{:else}{s.text}{/if}{/each}{"\u200b"}</div>
  <textarea bind:this={box} bind:value aria-label={label} {placeholder} {rows} role="combobox" aria-autocomplete="list" aria-expanded={open} aria-controls={`${uid}-list`}
    aria-activedescendant={open && options.length ? optId(sel) : undefined} {@attach grow} {@attach attach ?? (() => {})}
    onscroll={sync} onkeydown={key} oninput={e => { at(); if (q) onwant?.(); oninput?.(e); }} onkeyup={at} onclick={at} onfocus={() => { closedAt = null; at(); onwant?.(); }} onblur={() => { closedAt = q?.at ?? null; }}></textarea>
</div>
<div class="mm" id={`${uid}-list-box`} hidden={!open}>
  <p class="mm-h" id={`${uid}-hint`}>Mention to notify. An agent gets the thread.</p>
  <ul role="listbox" id={`${uid}-list`} aria-label="Mention" aria-describedby={`${uid}-hint`}>
    {#each open ? options : [] as o, i (o.kind + o.name)}
      <!-- The textarea keeps the focus: a press on an option picks it without taking the focus away. -->
      <li role="option" id={optId(i)} tabindex="-1" aria-selected={i === sel} class="mm-o" onpointerdown={e => e.preventDefault()} onclick={() => pick(o)} onkeydown={() => {}}>
        <span class={["av", o.kind !== "person" && "ag", o.kind === "agent" && o.elsewhere && "away"]} aria-hidden="true"></span><b>@{o.name}</b><span class="d">{o.detail}</span></li>
    {/each}
  </ul>
  {#if open && !options.length}<p class="mm-h">No one by that name</p>{/if}
</div>

<style>
  :global {
    .ta { position: relative; }
    .ta > .ta-bk { position: absolute; inset: 0; color: transparent; pointer-events: none; overflow: hidden; }
    .ta > textarea { max-height: calc(8 * 1.5em + 16px); overflow-x: hidden; overflow-y: auto; }
    .ta.capped > textarea, .ta.capped > .ta-bk { scrollbar-gutter: stable; }
    .ta > .ta-bk mark { color: transparent; border-radius: 4px; background: var(--hover); box-shadow: 0 0 0 2px var(--hover); }
    .ta > .ta-bk mark.ag { background: var(--accent-tint); box-shadow: 0 0 0 2px var(--accent-tint); }
    .mm { border-top: 1px solid var(--border); padding: 4px; text-align: start; }
    .mm[hidden] { display: none; }
    .mm ul { list-style: none; margin: 0; padding: 0; }
    .mm .mm-h { margin: 4px 8px; font-size: 11.5px; color: var(--muted); }
    .mm .mm-o { display: grid; grid-template-columns: 10px auto minmax(0, 1fr); gap: 8px; align-items: center; min-height: 30px; padding: 4px 8px; border-radius: 6px; cursor: pointer; font-size: 13px; color: var(--fg); }
    .mm .mm-o[aria-selected="true"], .mm .mm-o:hover { background: var(--hover); }
    .mm .mm-o b { font-weight: 600; white-space: nowrap; }
    .mm .mm-o .d { font-size: 12px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
    .mm .mm-o .av { width: 10px; height: 10px; border-radius: 50%; background: var(--you); }
    .mm .mm-o .av.ag { background: var(--agent); }
    /* An agent not on this artifact, which an @ brings here: its dot hollow. */
    .mm .mm-o .av.ag.away { background: transparent; box-shadow: inset 0 0 0 2px var(--agent); }
  }
</style>
