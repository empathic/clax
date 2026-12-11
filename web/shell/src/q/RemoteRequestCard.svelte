<svelte:options css="injected" />

<script lang="ts">
  // An agent's request to connect this Clax to another Clax instance, in
  // the owner's inbox (spec 2026-10-29-remote-instances §3): "<who> wants
  // to work on <name>", the page it asked for, the agent's reason, and
  // **Continue to <name>**, **Not now** and **Never for this Clax**, with
  // the code the instance's approval page will show (the one the agent
  // named). The first takes this tab straight to that approval page (when
  // its sign-in is a new one, with another code or none shown here, the
  // new code is shown first, with a count), where approving opens the
  // page asked for, or else comes back to the request's own page here
  // (`ConnectPage`);
  // when it would not come back, the approval page is linked instead. Not now holds the instance's requests off for a day; Never
  // mutes it until it is unmuted in Settings. While an agent is live an
  // answer may wait for the owner's confirmation: the card says where to
  // confirm, and the same answer pressed again presents it. An answered
  // request says how it went. Every answer is the owner's browser's (M20);
  // the daemon's refusals show as they are. Names and URLs are text.
  import type { InboxItem, InboxRemoteRequest } from "../api";
  import { relativeTime } from "../format";
  import { type Held, Refused } from "../held";
  import { refusal } from "../people/refusal";
  import { nav } from "../nav";
  import { remoteRequestTitle } from "./inbox-model";
  import Leaving from "../ui/Leaving.svelte";
  import { type Approval, type RemoteAnswer, answerRemote, pageOnOrigin, toApproval } from "./remote-api";

  let { item, now }: { item: InboxItem; now?: Date } = $props();
  // The request as an answer made here left it, until the item says so.
  let made = $state<InboxRemoteRequest["status"] | "connecting" | null>(null);
  // The approval a Continue led to: a code other than the one shown here
  // is shown before the tab goes.
  let approval = $state<Approval | null>(null);
  // Its code is the one shown here: the tab goes at once.
  let straight = $state(false);
  // The approval page, when it would not send this tab back here.
  const page = $derived(approval && !approval.comes_back ? approval.url : null);
  let busy = $state(false);
  let err = $state<string | null>(null);
  // An answer held for the owner's confirmation, until it is made again.
  let waiting = $state<{ answer: RemoteAnswer; held: Held } | null>(null);

  const r = $derived(item.remote_request ?? null);
  const shown = $derived(r?.user_code ?? null);
  const status = $derived(r?.status && r.status !== "open" ? r.status : made ?? r?.status ?? null);
  const OUTCOME: Record<string, string> = {
    connected: "Connected: the agent can work on it now",
    dismissed: "Not connected",
    muted: "Never for this Clax: unmute it in Settings, Remotes",
    expired: "Expired: nobody answered within a day",
  };
  const outcome = $derived(status === "connecting" ? (page ? `Approve on ${r?.name ?? "the other Clax"}; the agent is told once you do.` : `Opening ${r?.name ?? "the other Clax"} to approve…`) : status ? OUTCOME[status] ?? "" : "This request is gone");

  async function answer(a: RemoteAnswer) {
    if (!r || busy) return;
    busy = true; err = null; approval = null;
    const before = shown;
    try {
      const res = await answerRemote(r.id, a, waiting?.answer === a ? waiting.held.id : undefined);
      waiting = null;
      if (a === "connect") {
        approval = toApproval(res, pageOnOrigin(r));
        straight = !!approval?.code && approval.code === before;
        made = "connecting";
        if (approval?.comes_back && straight) nav.assign(approval.url);
      } else {
        made = res.request.status;
      }
    } catch (x) {
      // Only a held answer waits; a confirmation declined, expired or used is gone, and the next press asks afresh.
      waiting = x instanceof Refused && x.held ? { answer: a, held: x.held } : null;
      if (!waiting) err = refusal(x);
    } finally { busy = false; }
  }
</script>

<article class="rcard" data-request={r?.id ?? ""} data-status={status ?? "gone"} tabindex="-1" aria-label="Request to connect a Clax">
  <header class="chead">
    <span>{remoteRequestTitle(item)}</span>
    <time datetime={item.created_at}>{relativeTime(item.created_at, now ?? new Date())}</time>
  </header>
  {#if r?.url}<p class="meta">Page: {r.url}</p>{/if}
  {#if r?.reason}<p class="meta reason">“{r.reason}”</p>{/if}
  {#if item.artifact && item.thread}<p class="meta">Asked while working <a class="where" href={`/a/${item.artifact.id}?thread=${item.thread.id}`}>in a thread{item.artifact.title ? ` on ${item.artifact.title}` : ""}</a></p>{/if}
  {#if r && r.askers > 1}<p class="meta">{r.askers} agents asked</p>{/if}
  {#if status === "open"}
    {#if waiting}<p class="meta held" role="status">{waiting.held.message}, then answer again.</p>{/if}
    {#if shown}<p class="meta" data-testid="connect-code">{r?.name ?? "The other Clax"} will show the code <code>{shown}</code>. Check that it matches before you approve.</p>{/if}
    <div class="acts">
      <button type="button" class="primary" disabled={busy} onclick={() => answer("connect")}>Continue to {r?.name ?? "the other Clax"}</button>
      <button type="button" class="ghost" disabled={busy} onclick={() => answer("not_now")}>Not now</button>
      <button type="button" class="ghost" disabled={busy} onclick={() => answer("never")}>Never for this Clax</button>
    </div>
  {:else}
    {#if status === "connecting" && approval?.code}<p class="meta" data-testid="connect-code">{r?.name ?? "The other Clax"} will show the code <code>{approval.code}</code>. Check that it matches before you approve.</p>{/if}
    {#if status === "connecting" && approval?.comes_back && !straight}
      <Leaving to={approval.url} what={`Opening ${r?.name ?? "the other Clax"}`} />
    {:else}
      <p class="outcome" role="status">{outcome}</p>
    {/if}
    {#if page}<p class="meta">Open the approval page: <a href={page} target="_blank" rel="noopener noreferrer">{page}</a></p>{/if}
  {/if}
  {#if err}<p class="err" role="alert">{err}</p>{/if}
</article>

<style>
  :global {
    .rcard { position: relative; display: grid; gap: 6px; background: var(--card); border: 1px solid var(--border); border-left: 3px solid var(--agent); border-radius: var(--radius); padding: 11px 12px 10px 13px; min-width: 0; font-size: 13.5px; }
    .rcard:focus { outline: none; }
    .rcard:focus-visible { outline: 2px solid var(--focus); outline-offset: 2px; }
    .rcard:not([data-status="open"]) { border-left-color: var(--border-strong); }
    .rcard p { margin: 0; }
    .rcard .chead { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 8px; min-width: 0; font-weight: 600; overflow-wrap: anywhere; }
    .rcard .chead > span { min-width: 0; }
    .rcard time { margin-left: auto; font: 400 11.5px var(--font); color: var(--muted); white-space: nowrap; font-variant-numeric: tabular-nums; }
    .rcard .meta { color: var(--muted); font-size: 12.5px; overflow-wrap: anywhere; }
    .rcard a { color: var(--fg); text-decoration: underline; text-decoration-color: var(--border-strong); text-underline-offset: 2px; overflow-wrap: anywhere; }
    .rcard .acts { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 4px; }
    .rcard .acts button { max-width: 100%; white-space: normal; overflow-wrap: anywhere; text-align: start; }
    .rcard .outcome { font-weight: 600; font-size: 13px; }
    .rcard .err { color: var(--danger); font-size: 13px; }
    @media (max-width: 520px) { .rcard .acts button { flex: 1 1 100%; justify-content: flex-start; } }
  }
</style>
