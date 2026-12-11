<svelte:options css="injected" />

<script lang="ts">
  // A connection request's own page, `/inbox?connect=<id>` (spec
  // 2026-10-29-remote-instances §3): where the browser `connect_instance`
  // opens lands, with no gallery around it. One question, "Let <agent>
  // work on <name>?" (the person's own agent by its harness's product
  // name), the agent's reason and the page it is for, one **Continue to
  // <name>**, and **Not now** and **Never for this Clax** as small
  // answers, with the code the other Clax's approval page will show (the
  // one the agent named). The button takes this tab straight to that
  // approval page; when its sign-in is a new one, with another code or
  // none shown here, the new code is shown first, with a count.
  // When the request's page is on the origin just connected (the one
  // address from the agent this page follows), that page goes along as
  // the approval page's `next`, and Approve there opens it; the daemon
  // completes the connection by itself. Otherwise, and on Deny, the
  // approval page sends the tab back here with
  // `clax_signin=approved|denied`; once the request is connected the tab
  // goes on to that page, after a count the person can stop, or says
  // Connected and links it. A denial shows on the question. When the
  // approval page would not come back, it is linked and this page waits
  // for the answer itself. Answers held for the owner's confirmation say
  // where to confirm, as the inbox card does.
  import { onMount } from "svelte";
  import type { InboxItem, InboxRemoteRequest } from "../api";
  import { type Held, Refused } from "../held";
  import { nav } from "../nav";
  import { refusal } from "../people/refusal";
  import Leaving from "../ui/Leaving.svelte";
  import ThemeSwitch from "../ui/ThemeSwitch.svelte";
  import { remoteRequestWho } from "./inbox-model";
  import { type Approval, type RemoteAnswer, answerRemote, pageOnOrigin, remoteRequestItem, toApproval, waitRemote } from "./remote-api";

  const asked = new URLSearchParams(location.search);
  const id = asked.get("connect") ?? "";
  // Back from the approval page: how the person decided there.
  const came = asked.get("clax_signin");

  // Undefined while it is read; null once it is not found.
  let item = $state<InboxItem | null | undefined>(undefined);
  let status = $state<InboxRemoteRequest["status"] | "connecting" | "approving" | null>(null);
  // The approval a Continue led to: a code other than the one shown here
  // is shown before the tab goes.
  let approval = $state<Approval | null>(null);
  // Its code is the one shown here: the tab goes at once.
  let straight = $state(false);
  // The page this tab is about to go on to.
  let going = $state<string | null>(null);
  let busy = $state(false);
  let err = $state<string | null>(null);
  let waiting = $state<{ answer: RemoteAnswer; held: Held } | null>(null);

  const r = $derived(item ? item.remote_request ?? null : null);
  const name = $derived(r?.name ?? "the other Clax");
  const who = $derived(item ? remoteRequestWho(item) : "your agent");
  const target = $derived(r ? r.url ?? r.origin : null);
  const onward = $derived(r ? pageOnOrigin(r) : null);
  const shown = $derived(r?.user_code ?? null);

  /** Waits until the request is no longer open; then, approved there and
   * connected, goes on to its page when that is on the connected origin. */
  async function settle(approved: boolean) {
    for (;;) {
      const v = await waitRemote(id, 50);
      if (v.status !== "open") { status = v.status; break; }
      if (v.retry_after_s) await new Promise(ok => setTimeout(ok, v.retry_after_s! * 1000));
    }
    if (approved) goOn();
  }

  function goOn() {
    going = status === "connected" ? onward : null;
  }

  async function answer(a: RemoteAnswer) {
    if (!r || busy) return;
    busy = true; err = null;
    const before = shown;
    try {
      const res = await answerRemote(r.id, a, waiting?.answer === a ? waiting.held.id : undefined);
      waiting = null;
      if (a === "connect") {
        approval = toApproval(res, onward);
        straight = !!approval?.code && approval.code === before;
        status = approval && !approval.comes_back ? "approving" : "connecting";
        if (status === "approving") void settle(true).catch(x => { err = refusal(x); });
        else if (approval && straight) nav.assign(approval.url);
      } else {
        status = res.request.status;
      }
    } catch (x) {
      waiting = x instanceof Refused && x.held ? { answer: a, held: x.held } : null;
      if (!waiting) err = refusal(x);
    } finally { busy = false; }
  }

  onMount(async () => {
    document.title = "Connect a Clax · Clax";
    if (came) {
      const q = new URLSearchParams(location.search);
      q.delete("clax_signin");
      history.replaceState(history.state, "", `${location.pathname}?${q}`);
    }
    try { item = await remoteRequestItem(id); } catch (x) { err = refusal(x); return; }
    if (!item) return;
    status = item.remote_request?.status ?? null;
    if (came && status === "open") {
      status = "connecting";
      await settle(came === "approved").catch(x => { err = refusal(x); });
    } else if (came === "approved") goOn();
  });
</script>

{#snippet code()}
  {#if approval?.code}<p class="code" data-testid="connect-code">{name} will show the code <code>{approval.code}</code>. Check that it matches before you approve.</p>{/if}
{/snippet}

<header class="gbar">
  <a href="/" class="home" aria-label="Gallery"><span class="mark" data-size="bar" role="img" aria-label="Clax"><svg class="mk" viewBox="0 0 40 24" aria-hidden="true" focusable="false"><path class="l" d="M2 2.5a9.5 9.5 0 0 1 0 19" fill="none" stroke-width="4.2"/><path class="r" d="M38 2.5a9.5 9.5 0 0 0 0 19" fill="none" stroke-width="4.2"/><circle cx="20" cy="12" r="2.6"/></svg></span></a><h1>Clax</h1><span class="gsp"></span><ThemeSwitch />
</header>
<main class="connect">
  <section class="cncard" data-request={id} data-status={status ?? (item === null ? "gone" : "")} aria-labelledby="cn-h">
    {#if item === undefined}
      {#if !err}<p class="muted">Reading the request…</p>{/if}
    {:else if !item || !r}
      <h2 id="cn-h">This request is gone</h2>
      <p class="muted">It was answered, or a day passed. <a href="/inbox">Open the inbox</a></p>
    {:else}
      <h2 id="cn-h">Let {who} work on {name}?</h2>
      {#if r.reason}<p class="reason">“{r.reason}”</p>{/if}
      {#if r.url}<p class="for">Page: <span class="url">{r.url}</span></p>{/if}
      <p class="muted">{r.origin.endsWith(`//${name}`) ? "" : `${name} is at ${r.origin}. `}You approve on {name} as yourself{onward ? ". Approving opens the page there." : ", then come back here."}</p>
      {#if status === "open"}
        {#if came === "denied"}<p class="outcome">You denied it on {name}.</p>{/if}
        {#if waiting}<p class="held" role="status">{waiting.held.message}, then answer again.</p>{/if}
        {#if shown}<p class="code" data-testid="connect-code">{name} will show the code <code>{shown}</code>. Check that it matches before you approve.</p>{/if}
        <div class="acts">
          <button type="button" class="primary" disabled={busy} onclick={() => answer("connect")}>Continue to {name}</button>
          <span class="others"><button type="button" class="ghost" disabled={busy} onclick={() => answer("not_now")}>Not now</button><button type="button" class="ghost" disabled={busy} onclick={() => answer("never")}>Never for this Clax</button></span>
        </div>
      {:else if status === "approving"}
        {@render code()}
        <p class="outcome" role="status">Approve on {name}: <a href={approval?.url} target="_blank" rel="noopener noreferrer">open its approval page</a>. This page goes on once you do.</p>
      {:else if status === "connecting" && approval && !straight}
        {@render code()}
        <Leaving to={approval.url} what={`Opening ${name}`} />
      {:else if status === "connecting"}
        <p class="outcome" role="status">{came === "approved" ? `Connecting to ${name}…` : came === "denied" ? "Telling the agent…" : `Taking you to ${name} to approve…`}</p>
      {:else if status === "connected"}
        {#if going}
          <Leaving to={going} what={`Connected. Opening the page on ${name}`} stay={() => { going = null; }} />
        {:else}
          <p class="outcome" role="status">Connected: the agent can work on it now.</p>
          {#if target}<p><a class="go" href={target}>{r.url ? "Open the page" : `Open ${name}`}</a></p>{/if}
        {/if}
      {:else if status === "dismissed"}
        <p class="outcome" role="status">{came === "denied" ? `You denied it on ${name}. The agent is told, and asks for ${name} wait a day.` : `Not connected. Asks for ${name} wait a day.`}</p>
      {:else if status === "muted"}
        <p class="outcome" role="status">Never for this Clax: unmute it in Settings, Remotes.</p>
      {:else if status === "expired"}
        <p class="outcome" role="status">Expired: nobody answered within a day.</p>
      {/if}
    {/if}
    {#if err}<p class="err" role="alert">{err}</p>{/if}
  </section>
</main>

<style>
  :global {
    .gbar .gsp { flex: 1; }
    .connect { max-width: 520px; margin: 0 auto; padding: 48px var(--gutter) 40px; }
    .connect .cncard { background: var(--card); border: 1px solid var(--border); border-radius: var(--radius); padding: 22px 24px 24px; display: flex; flex-direction: column; gap: 12px; }
    .connect h2 { margin: 0; font-size: 22px; line-height: 1.25; overflow-wrap: anywhere; }
    .connect p { margin: 0; font-size: 14.5px; line-height: 1.5; overflow-wrap: anywhere; }
    .connect .reason { font-size: 15px; }
    .connect .url { font: 13px var(--mono); }
    .connect .muted { color: var(--muted); font-size: 13px; }
    .connect .outcome { font-weight: 600; }
    .connect .held { color: var(--muted); font-size: 13px; }
    .connect .acts { display: flex; flex-wrap: wrap; align-items: center; gap: 10px 14px; margin-top: 4px; }
    .connect .acts .others { display: inline-flex; flex-wrap: wrap; gap: 4px; }
    .connect .acts .others button { font-size: 13px; color: var(--muted); }
    .connect a { color: var(--fg); }
    .connect .err { color: var(--danger); font-size: 13.5px; }
    @media (max-width: 520px) {
      .connect { padding-top: 24px; }
      .connect .cncard { padding: 18px 16px 20px; }
      .connect .acts button.primary { flex: 1 1 100%; justify-content: center; }
    }
  }
</style>
