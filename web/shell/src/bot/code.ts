// A script's code as the run panel shows it formatted: JavaScript read into
// tokens, laid out one statement to a line with two-space indents, each run
// of text carrying the class that colours it. A layout only: joining the
// runs' text and removing the white space gives the source with its white
// space removed, so nothing a script said is added, dropped or reordered.
// Source that does not read as JavaScript still comes out whole; only its
// colours and breaks may be off, and the panel keeps the raw text a toggle
// away.

/** A run of formatted code: its text and, when coloured, its class
 * (`kw` a keyword, `str` a string, template or regular expression, `num` a
 * number or literal, `com` a comment). */
export type Run = { t: string; k?: "kw" | "str" | "num" | "com" };

type Tok = { t: string; k?: Run["k"]; nl: number; sp: boolean };

const KEYWORDS = new Set("as async await break case catch class const continue default delete do else export extends finally for from function if import in instanceof let new of return static switch throw try typeof var void while yield".split(" "));
const LITERALS = new Set(["true", "false", "null", "undefined", "NaN", "Infinity"]);
// After these a `/` starts a regular expression, not a division.
const BEFORE_REGEX = new Set(["return", "typeof", "case", "do", "else", "in", "of", "delete", "void", "throw", "new", "await", "yield"]);
const OPS = /^(?:>>>=|\.\.\.|===|!==|\*\*=|<<=|>>=|>>>|&&=|\|\|=|\?\?=|=>|==|!=|<=|>=|&&|\|\||\?\?|\?\.|\+\+|--|\+=|-=|\*=|\/=|%=|&=|\|=|\^=|\*\*|<<|>>)/;

/** The end of the string or template opened at `i`, past its closing quote. */
function quoted(src: string, i: number): number {
  const q = src[i];
  for (i++; i < src.length; i++) {
    const c = src[i];
    if (c === "\\") i++;
    else if (c === q) return i + 1;
    else if (q === "`" && c === "$" && src[i + 1] === "{") {
      // A substitution: skipped to its closing brace, strings in it too.
      let depth = 1;
      for (i += 2; i < src.length && depth; i++) {
        const d = src[i];
        if (d === "'" || d === '"' || d === "`") i = quoted(src, i) - 1;
        else if (d === "{") depth++;
        else if (d === "}") depth--;
      }
      i--;
    } else if (q !== "`" && c === "\n") return i;
  }
  return src.length;
}

/** The end of the regular expression opened at `i`, past its flags; `i`
 * when the line ends before it closes (a division after all). */
function regex(src: string, i: number): number {
  let cls = false;
  for (let j = i + 1; j < src.length; j++) {
    const c = src[j];
    if (c === "\n") return i;
    if (c === "\\") j++;
    else if (c === "[") cls = true;
    else if (c === "]") cls = false;
    else if (c === "/" && !cls) { j++; while (/[a-z]/i.test(src[j] ?? "")) j++; return j; }
  }
  return i;
}

function tokens(src: string): Tok[] {
  const out: Tok[] = [];
  let i = 0, nl = 0, sp = false;
  const push = (end: number, k?: Run["k"]) => { out.push({ t: src.slice(i, end), k, nl, sp }); i = end; nl = 0; sp = false; };
  while (i < src.length) {
    const c = src[i], rest = src.slice(i, i + 4);
    if (/\s/.test(c)) { if (c === "\n") nl++; sp = true; i++; continue; }
    const last = out[out.length - 1];
    if (rest.startsWith("//")) { const e = src.indexOf("\n", i); push(e < 0 ? src.length : e, "com"); continue; }
    if (rest.startsWith("/*")) { const e = src.indexOf("*/", i + 2); push(e < 0 ? src.length : e + 2, "com"); continue; }
    if (c === "'" || c === '"' || c === "`") { push(quoted(src, i), "str"); continue; }
    if (c === "/" && (!last || last.k === "com" || (last.k === "kw" ? BEFORE_REGEX.has(last.t) : !last.k && !/[\w$)\]}]$/.test(last.t)))) {
      const e = regex(src, i);
      if (e > i) { push(e, "str"); continue; }
    }
    let m = /^(?:\d[\w.]*|\.\d[\w.]*)/.exec(src.slice(i, i + 64));
    if (m) { push(i + m[0].length, "num"); continue; }
    m = /^[A-Za-z_$][\w$]*/.exec(src.slice(i, i + 256));
    if (m) {
      // A keyword's name after a dot is a property (`x.delete`).
      const prop = last?.t === "." || last?.t === "?.";
      push(i + m[0].length, prop ? undefined : KEYWORDS.has(m[0]) ? "kw" : LITERALS.has(m[0]) ? "num" : undefined);
      continue;
    }
    m = OPS.exec(rest);
    push(i + (m ? m[0].length : 1));
  }
  return out;
}

const OPEN: Record<string, string> = { "(": ")", "[": "]", "{": "}" };
// What a closing brace is followed by on its own line.
const AFTER_CLOSE = new Set(["else", "catch", "finally", ")", "]", ",", ";", ".", "?.", "while", "from", "as"]);

/** Whether the brace at `at` opens a short group kept on its line: it
 * closes within a dozen tokens with no statement, brace or line break in it. */
function short(toks: Tok[], at: number): boolean {
  for (let j = at + 1; j < toks.length && j <= at + 13; j++) {
    const t = toks[j];
    if (t.nl || t.k === "com") return false;
    if (t.k) continue;
    if (t.t === "}") return true;
    if (t.t === "{" || t.t === ";") return false;
  }
  return false;
}

/** `src` formatted: its runs, in order. */
export function format(src: string): Run[] {
  const toks = tokens(src);
  const runs: Run[] = [];
  const add = (t: string, k?: Run["k"]) => {
    const last = runs[runs.length - 1];
    if (last && last.k === k) last.t += t; else runs.push(k ? { t, k } : { t });
  };
  // Open groups, innermost last: `b` a block broken over lines, `i` a brace
  // group kept on its line, `p` parentheses or brackets.
  const stack: string[] = [];
  const blocks = () => stack.filter(s => s === "b").length;
  const inParens = () => { const s = stack[stack.length - 1]; return s === "p" || s === "i"; };
  // Whether the line being written continues a statement begun above it.
  let prev: Tok | null = null, broke = true;
  for (let n = 0; n < toks.length; n++) {
    const tok = toks[n];
    const plain = !tok.k;
    const closes = plain && (tok.t === ")" || tok.t === "]" || tok.t === "}");
    const top = stack[stack.length - 1];
    let brk = broke || tok.nl > 0;
    if (closes && tok.t === "}" && top === "b") brk = true;
    if (closes) stack.pop();
    if (prev) {
      if (brk) {
        const ended = broke || (!prev.k && /^[;{},]$/.test(prev.t)) || prev.k === "com";
        const depth = blocks() + (closes ? 0 : (inParens() ? 1 : 0) + (ended || inParens() ? 0 : 1));
        add((tok.nl > 1 ? "\n\n" : "\n") + "  ".repeat(depth));
      } else {
        const open = !prev.k && prev.t === "{", close = closes && tok.t === "}";
        if (open && close ? false : tok.sp || open || close || (!prev.k && prev.t === "}" && tok.k === "kw")) add(" ");
      }
    }
    add(tok.t, tok.k);
    broke = false;
    if (plain && OPEN[tok.t]) {
      if (tok.t !== "{") stack.push("p");
      else if (short(toks, n)) stack.push("i");
      else { stack.push("b"); broke = true; }
    } else if (plain && tok.t === ";" && !inParens()) broke = true;
    else if (closes && tok.t === "}" && top === "b") {
      const next = toks[n + 1];
      broke = !!next && !(!next.k || next.k === "kw" ? AFTER_CLOSE.has(next.t) : false);
    } else if (tok.k === "com" && tok.t.startsWith("//")) broke = true;
    prev = tok;
  }
  return runs;
}
