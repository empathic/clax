<!-- Its CSS travels with it: the shell loads it lazily, and its HTML carries none of it. -->
<svelte:options css="injected" />

<script lang="ts">
  // The report page of a Clax page opened at its own address (model.ts): what
  // the report is about and everything that will be sent, one labelled box,
  // and Send. Nothing is minted or sent before Send, and a refusal keeps the
  // words typed. The box takes the focus and is described by where the report
  // goes, so a screen reader says both at once.
  import { onMount, tick } from "svelte";
  import { failureText } from "../../../overlay/src/model";
  import type { Report } from "../../../sdk/src/types";
  import { reportHref } from "../queues/model";
  import { NoSubject, type Subject, readSubject, reportOf, seenOf, send } from "./model";

  const origin = location.origin;
  let subject = $state<Subject | null>(null);
  let text = $state("");
  let said = $state("");
  let error = $state<string | null>(null);
  let busy = $state(false);
  let sent = $state<Report | null>(null);
  let box = $state<HTMLTextAreaElement>();
  let done = $state<HTMLHeadingElement>();

  // The very report Send sends, so what is shown is what is sent.
  const outgoing = $derived(subject && reportOf(subject, text, origin));
  const queueName = $derived(subject && (subject.queueName ?? subject.queue));

  onMount(async () => {
    document.title = "Report a problem · Clax";
    const seen = seenOf(location.pathname, location.search);
    if (!seen) { error = "This address names no Clax page. Press Report on the page again."; return; }
    try {
      subject = await readSubject(seen, origin);
      document.title = `Report: ${subject.title} · Clax`;
      await tick();
      box?.focus();
    } catch (x) {
      error = x instanceof NoSubject ? x.message : `Clax could not read the page: ${failureText(x)}`;
    }
  });

  async function submit(): Promise<void> {
    if (!subject || !outgoing?.body || busy) return;
    busy = true;
    said = "Sending…";
    try {
      sent = await send(subject.queue, outgoing, origin);
      said = "";
      await tick();
      done?.focus();
    } catch (x) {
      said = `Not sent: ${failureText(x)} Your words are still here.`;
    } finally {
      busy = false;
    }
  }
</script>

<main class="raw">
  {#if sent}
    <h1 bind:this={done} tabindex="-1">Report sent to {queueName}</h1>
    <!-- Only the queue's own people may open its reports there; Clax lists the queue to them alone. -->
    {#if subject?.queueName}<p><a href={reportHref(subject.queue, sent.id)}>Open the report</a></p>{/if}
    <p>You can close this tab and go back to the page.</p>
  {:else}
    <h1>Report a problem</h1>
    {#if error}
      <p role="alert">{error}</p>
    {:else if subject && outgoing}
      <p id="raw-about">About “{outgoing.title}”, version {outgoing.revision}. It goes to the queue {queueName}.</p>
      <form onsubmit={e => { e.preventDefault(); void submit(); }}>
        <label for="raw-text">Report</label>
        <textarea id="raw-text" rows="6" aria-describedby="raw-about" bind:this={box} bind:value={text}
          onkeydown={e => { if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); void submit(); } }}></textarea>
        <h2 id="raw-sent">What will be sent</h2>
        <dl aria-labelledby="raw-sent">
          <dt>Your report</dt><dd class="words">{outgoing.body || "Nothing typed yet."}</dd>
          <dt>Page</dt><dd>{outgoing.title}, ID {subject.seen.id}, version {outgoing.revision}, file {subject.seen.file}</dd>
          <dt>Address</dt><dd>{outgoing.url}</dd>
          <dt>Queue</dt><dd>{queueName}</dd>
          <dt>From</dt><dd>{subject.person ?? "Your Clax account"}, with the name and GitHub login Clax has for you</dd>
        </dl>
        <p class="hint">No screenshot and no browser details are sent.</p>
        <button type="submit" class="primary" disabled={!outgoing.body}>Send report</button>
      </form>
    {:else}
      <p class="hint">Reading the page's details…</p>
    {/if}
  {/if}
  <!-- Always there, so what is said here is announced and moves nothing above. -->
  <p class="said" role="status">{said}</p>
</main>

<style>
  .raw { display: grid; gap: 10px; max-width: 40rem; margin: 0 auto; padding: 24px var(--gutter, 16px) 32px; font: 14px/1.5 var(--font); color: var(--fg); }
  h1 { margin: 0; font-size: 18px; font-weight: 600; overflow-wrap: anywhere; }
  h1:focus { outline: none; }
  h2 { margin: 6px 0 0; font-size: 14px; font-weight: 600; }
  p { margin: 0; overflow-wrap: anywhere; }
  form { display: grid; gap: 8px; }
  label { font-weight: 600; }
  textarea { width: 100%; box-sizing: border-box; font: inherit; resize: vertical; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 4px 14px; margin: 0; }
  dt { color: var(--muted); }
  dd { margin: 0; overflow-wrap: anywhere; }
  .words { white-space: pre-wrap; }
  .hint { color: var(--muted); }
  .said { min-height: 1.5em; }
  button { justify-self: start; }
</style>
