## When to publish

Publish when the result is something the person should look at or interact with
in a browser: a page, a small app, a dashboard, a chart, a report, a prototype,
a visual explanation. Do not publish for answers that read fine as chat text, or
for files that belong in the repository.

Publish a new artifact for a new piece of work. To change something you already
published (or the person asks for an edit), publish a new version of the same
artifact by passing its `id` or `url`. Tell the person the URL from the result;
call `open` only when they want it shown in their browser.
