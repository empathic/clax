/**
 * Where a page registers WebMCP tools. The draft of 18 December 2026
 * (webmachinelearning.github.io/webmcp) has `window.toolManager`; browsers
 * before it have `document.modelContext`, and older ones
 * `navigator.modelContext`. The first with a `registerTool` function is
 * used; a page in a browser with none registers nothing.
 *
 * A tool manager reads what describes a tool from `naturalLanguageProperties`,
 * its output schema required, and shows a browser agent no tool without them;
 * the older two read it from the tool itself. A tool lasts until its signal
 * aborts, or on the oldest until it is unregistered by name.
 */
export interface PageTool {
  name: string;
  description: string;
  inputSchema: object;
  annotations?: object;
  execute(input: Record<string, unknown>): Promise<object>;
}

interface Host {
  registerTool(tool: object, opts: { signal: AbortSignal }): unknown;
  unregisterTool?(name: string): void;
}

/** Registers `tools` on `win`'s page; the answer removes them. */
export function registerPageTools(win: Window, tools: readonly PageTool[]): () => void {
  const at = (o: unknown, key: string) => (o as Record<string, Host | undefined>)[key];
  const manager = at(win, "toolManager");
  const host = [manager, at(win.document, "modelContext"), at(win.navigator, "modelContext")].find(h => typeof h?.registerTool === "function");
  if (!host) return () => {};
  const ac = new AbortController();
  const names = new Set<string>();
  for (const t of tools) {
    const { name, execute, description, inputSchema, annotations = {} } = t;
    const tool = host === manager
      ? { name, execute, naturalLanguageProperties: { description, inputSchema, outputSchema: { type: "object" }, annotations } }
      : t;
    try {
      const given = Promise.resolve(host.registerTool(tool, { signal: ac.signal }));
      names.add(name);
      // It rejects for a name already registered, which is not ours to remove, and when the tool is removed.
      given.catch(() => names.delete(name));
    } catch {
      // Refused, as a name already registered is: that one answers.
    }
  }
  return () => {
    ac.abort();
    for (const n of names) { try { host.unregisterTool?.(n); } catch { /* already gone */ } }
  };
}
