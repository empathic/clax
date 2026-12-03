# sample: asking a model from the page

`sample` lets the page ask Claude one question, with no tools, and show
the answer. It is not the way to put an AI in a clax: a pack's agent is
(guide `clax/packs`), and works on every Clax. Use `sample` only when
the person asks for it by name, or for a one-shot rewrite of text the
page holds (a summary, a translation) that needs no tools and none of
the clax's documents, and only when your prompt says this Clax serves
it. If it does not, do not build on it: build a pack, or say plainly
that this Clax serves no `sample`.

## Where it works

Only on a Clax whose `sample` key is set up (`[sample]` in its
configuration; ClaxBot's own key is another setting), in the person's
own browser, once the version declaring `sample` is approved in Clax and
the person allows the app on its first call. Everywhere else
`use("sample")` resolves `null`: other viewers, a Clax with no `sample`
key, and the hosted Worker, which serves no model to pages. The page
must work without it and say why the feature is off.

## Declare it

```json
{"capabilities": {"sample": {}}}
```

in `clax.json`. Publishing never approves it: after the publish, tell
the person to approve `sample` in Clax (it is shown as "Claude").

## A minimal call

```js
const sample = await window.claude?.use("sample");
askButton.onclick = async () => {
  if (!sample) { out.textContent = "Asking Claude is off here: the owner approves it in Clax."; return; }
  askButton.disabled = true;
  out.textContent = "Thinking...";
  try {
    const { text } = await sample(
      "You are Mo, a friendly bartender. Recommend one drink for this guest " +
      "in two sentences.\n\nGuest: " + question.value,
      { onText: ({ text }) => { out.textContent = text; } },
    );
    out.textContent = text;
  } catch (e) {
    out.textContent = e.text ?? `Claude could not answer (${e.code}).`;
  } finally {
    askButton.disabled = false;
  }
};
```

- `sample(input, options)`: `input` is a prompt string, or turns
  `[{role: "user" | "assistant", content}]` that start and end on a user
  turn; for a chat, keep the turns in the page and send them each time.
  There is no system prompt: put the instructions, the data and the
  output format in `input` (at most 64 KiB of text).
- `sample.json(input, options)` parses the answer as JSON;
  `invalid_json` when it is not.
- `options`: `onText` to stream, `signal` (an `AbortController`'s) to
  stop, `modelTier` (`"quick"` answers in seconds), `cache: false` for a
  chat. Each call is independent: Claude sees only `input`.
- Call it from a person's action (a button), never from a loop or a
  timer. Every failure rejects with `{code, message, text?}`; branch on
  `code` (`not_granted`, `rate_limited`, `refused`, ...), never retry by
  itself.

## Cost

Each call spends the person's key, up to a daily cost cap per app
(`daily_cost_cap_usd`, $0.50 a day by default); past it calls reject
`rate_limited`.

## Checking the work

`clax.draft.check()` checks the page; nothing checks a call until the
person uses it. Make the page render a clear state for `null` and for
each failure, and say in your reply what the person must approve.
