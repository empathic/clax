In Antigravity the server is named `clax-antigravity_clax`, and a Clax tool
is called in one of two ways:

- Eleven tools are in your context with their descriptions and are called
  under their own names, `mcp_clax-antigravity_clax_<tool>`: `publish`,
  `read`, `list`, `open`, `status`, `watch`, `wait_for_feedback`,
  `working`, `comments_read`, `comments_reply` and `comments_resolve`, for
  example `mcp_clax-antigravity_clax_publish`.
- Every other tool (`ask`, `where_to_ask`, `delete`, the `db_*` and
  `queue_*` tools, and the rest) is called through `call_mcp_tool` with
  `ServerName: "clax-antigravity_clax"`, `ToolName` (the tool's name, such
  as `ask`) and `Arguments`. Read its schema first, from
  `~/.gemini/antigravity-cli/mcp/clax-antigravity_clax/<tool>.json`.

The rest of this skill names the tools by their short names.

Use these tools for everything Clax does; do not run the `clax` command in
the shell. In Antigravity's default mode your shell commands run in a
sandbox that cannot connect to the Clax server on 127.0.0.1; the tools run
outside it. Do not run this plugin's wrapper in the shell either: where
"Comment loop" says to run `scripts/ensure-clax.sh exec extension install`,
ask the person to run
`~/.gemini/config/plugins/clax-antigravity/scripts/ensure-clax.sh exec extension install`
in their own terminal (`clax init` also installs the extension).

Antigravity asks the person before each Clax tool call unless they allowed
them all with the rule `mcp(clax-antigravity_clax/*)` (`clax init --agent
antigravity` offers to add it).

Use absolute paths for every local file argument.
