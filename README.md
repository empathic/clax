# Clax

## 60 Seconds to clax-pilled

1) Install the plugin
2) Create a clax.  Examples:
  - "Visualize NYC 311 service requests for me as a clax"
  - "Clax me an LCARS style ringbuffer interface of Hacker News"
  - "Clax me a Tower Defense in the style of an illuminated manuscript"
3) Click on some part of the clax (at http://localhost:7480) and ask for it to change

---

Your coding agent can build you a page: a report, a dashboard, a prototype,
a chart. Clax gives those pages a home on your own machine.

- **Agents publish.** Claude Code, Codex, Pi and Grok Build publish HTML
  pages to Clax, and every version is kept.
- **You look and comment.** Open the gallery in your browser, point at
  anything on a page, and leave a comment.
- **Agents act on it.** Send a comment to the agent and it gets it, makes
  the change, publishes a new version and replies.

Everything runs locally, at <http://localhost:7480>. Nothing needs an account.

## Install

Install the plugin and ask "give me a clax that..." and that's it.

The plugin downloads the Clax release it needs on first use (about 10 MB,
checked against a pinned checksum) and starts Clax when an agent first calls it.

In Manual mode, the harness asks before each Clax tool call until you allow
them. To allow them all, add `"mcp__plugin_clax_clax__*"` to `permissions.allow`
in `~/.claude/settings.json`, or pick what to allow with `/permissions`. The
[plugin's README](plugins/claude-code/README.md#allowing-the-tools) lists the
read-only tools if you'd rather allow just those.

### Claude Code

```sh
claude plugin marketplace add empathic/clax && claude plugin install clax@clax
```

### Codex

```sh
codex plugin marketplace add empathic/clax && codex plugin add clax@clax
```

### Grok Build

```sh
grok plugin install empathic/clax#plugins/clax-grok --trust
```

### Antigravity

```sh
agy plugin install https://github.com/empathic/clax/tree/main/plugins/clax-antigravity
```

### Pi

```sh
pi install npm:@empathic/clax-pi
```

### Every harness at once

Install the `clax` command, then let it set up every harness it finds on
your `PATH`.

```sh
curl -fsSL https://github.com/empathic/clax/releases/latest/download/install.sh | bash
clax init
```

`install.sh` puts `clax` in `~/.local/bin` after checking it against the
release's checksums. `clax init` registers the Clax plugin with Claude
Code, Codex, Pi, Grok Build and opencode, whichever are installed, and sets up the
Chrome extension. Start a new session in each harness afterwards. Run the
same two commands again to upgrade.

A few things differ by harness:

- **Codex** stops to ask before tools that replace or remove data.
  `clax init` offers, once, to approve those for you.
- **Grok Build** asks before every tool call. For headless runs, pass
  `--always-approve` or `--allow 'MCPTool(clax_grok__*)'`.
- **Pi**, **Codex** and **opencode** start a new turn when you send them a
  comment, even when the session is idle.
- **opencode** gets its plugin only from `clax init`.

You can also install each plugin from a clone of this repository, with no
build needed. See [Install](docs/usage.md#install) in the usage guide.

Prebuilt releases cover macOS (Apple silicon and Intel) and Linux (x86-64
and arm64).

## Contact Us!

Questions?  Want to grab coffee in NYC?  Send our CTO an email!  alex@clax.dev
