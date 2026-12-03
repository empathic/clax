// A line diff of two texts, for the Inspect page's Files compared between
// two versions (inspect/InspectFiles.svelte). The common head and tail are matched first; what is
// left between is matched by a longest common subsequence of lines. When
// that middle is too large to match (more than `limit` cells), every line
// of it is shown as removed and then added: the diff is coarser, never
// shorter, so no line of either text is left out.

/** One line of a diff: kept (`same`), only in the text before (`del`), or only in the text after (`add`). */
export type DiffLine = { kind: "same" | "del" | "add"; text: string };

// A final newline ends the last line rather than starting another.
const lines = (t: string): string[] => (t === "" ? [] : t.replace(/\r\n/g, "\n").replace(/\n$/, "").split("\n"));

/** The lines of `before` and `after` as a diff, in order. */
export function lineDiff(before: string, after: string, limit = 4_000_000): DiffLine[] {
  const a = lines(before), b = lines(after);
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const x = a.slice(head, a.length - tail), y = b.slice(head, b.length - tail);
  const out: DiffLine[] = a.slice(0, head).map(text => ({ kind: "same", text }));
  const n = x.length, m = y.length;
  if ((n + 1) * (m + 1) > limit) {
    for (const text of x) out.push({ kind: "del", text });
    for (const text of y) out.push({ kind: "add", text });
  } else {
    // len[i * (m + 1) + j]: the longest common subsequence of x[i..] and y[j..].
    const w = m + 1;
    const len = new Uint32Array((n + 1) * w);
    for (let i = n - 1; i >= 0; i--) {
      for (let j = m - 1; j >= 0; j--) {
        len[i * w + j] = x[i] === y[j] ? len[(i + 1) * w + j + 1] + 1 : Math.max(len[(i + 1) * w + j], len[i * w + j + 1]);
      }
    }
    let i = 0, j = 0;
    while (i < n && j < m) {
      if (x[i] === y[j]) { out.push({ kind: "same", text: x[i] }); i++; j++; }
      else if (len[(i + 1) * w + j] >= len[i * w + j + 1]) out.push({ kind: "del", text: x[i++] });
      else out.push({ kind: "add", text: y[j++] });
    }
    while (i < n) out.push({ kind: "del", text: x[i++] });
    while (j < m) out.push({ kind: "add", text: y[j++] });
  }
  for (const text of a.slice(a.length - tail)) out.push({ kind: "same", text });
  return out;
}
