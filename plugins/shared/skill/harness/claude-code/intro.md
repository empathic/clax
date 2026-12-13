Installed as a plugin the tools are named `mcp__plugin_clax_clax__<tool>`,
for example `mcp__plugin_clax_clax__publish`. The plugin's commands
`/clax:comments`, `/clax:watch` and `/clax:wait` drive the comment
loop below; `/clax:steward` watches artifacts and has subagents do the
work each comment asks for.

Grok Build also loads this plugin when it is enabled there; in Grok it does
nothing, and Clax runs from the clax-grok plugin instead. The same holds in
Antigravity after `agy plugin import claude`: there Clax runs from the
clax-antigravity plugin.
