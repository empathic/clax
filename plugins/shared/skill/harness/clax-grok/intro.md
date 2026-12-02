In Grok Build the tools are reached through `use_tool` with the qualified
name `clax_grok__<tool>`, for example `clax_grok__publish`; `search_tool`
finds them. Grok asks before each call unless the person allows
`MCPTool(clax_grok__*)`.

Use absolute paths for every local file argument.
