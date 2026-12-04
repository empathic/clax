Your built-in AskUserQuestion follows the same rule, and its hook tells
Clax for you: do not post `ask` with `in_terminal: true` for it. When the
suggestion names the terminal, its dialog shows at once and Clax shows
beside your page that you are asking in the terminal; when it names Clax,
it waits there (the status line says so) and the person may choose
**Answer in the terminal**. If they choose **Ask me here** in Clax, ask it
again with `ask`; the terminal dialog stays until they press Esc.
