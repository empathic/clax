import { describe, expect, it } from "vitest";
import { type Run, format } from "./code";

const text = (runs: Run[]) => runs.map(r => r.t).join("");
const squeeze = (s: string) => s.replace(/\s+/g, "");
const of = (runs: Run[], k: Run["k"]) => runs.filter(r => r.k === k).map(r => r.t);

describe("format", () => {
  it("puts_each_statement_of_a_one_line_script_on_its_own_line_indented_by_its_blocks", () => {
    const src = 'const files = await clax.files.list(); console.log(JSON.stringify(files)); for (const f of files) { if (/\\.(html|css)$/.test(f.path) && f.bytes < 30000) { const s = await clax.files.read(f.path); console.log("=== "+f.path+"\\n"+s); } }';
    expect(text(format(src))).toBe([
      "const files = await clax.files.list();",
      "console.log(JSON.stringify(files));",
      "for (const f of files) {",
      "  if (/\\.(html|css)$/.test(f.path) && f.bytes < 30000) {",
      "    const s = await clax.files.read(f.path);",
      '    console.log("=== "+f.path+"\\n"+s);',
      "  }",
      "}",
    ].join("\n"));
  });

  it("keeps_a_for_header_and_a_short_object_on_their_line", () => {
    const src = 'for (let i = 0; i < 3; i++) { await clax.db.set("c", "d" + i, {n: i}, { if_version: 2 }); } return {};';
    expect(text(format(src))).toBe([
      "for (let i = 0; i < 3; i++) {",
      '  await clax.db.set("c", "d" + i, { n: i }, { if_version: 2 });',
      "}",
      "return {};",
    ].join("\n"));
  });

  it("keeps_else_catch_and_a_callbacks_close_on_the_closing_braces_line", () => {
    const src = "try { if (a) { b(); } else { c(); } } catch (e) { d(e); } xs.forEach(x => { y(x); z(); });";
    expect(text(format(src))).toBe([
      "try {",
      "  if (a) {",
      "    b();",
      "  } else {",
      "    c();",
      "  }",
      "} catch (e) {",
      "  d(e);",
      "}",
      "xs.forEach(x => {",
      "  y(x);",
      "  z();",
      "});",
    ].join("\n"));
  });

  it("keeps_the_sources_own_line_breaks_and_one_blank_line_and_sets_the_indents_itself", () => {
    const src = "const a = [\n        1,\n        2,\n];\n\n\n\n      // then\n   const p = clax.threads\n  .read(id);";
    expect(text(format(src))).toBe("const a = [\n  1,\n  2,\n];\n\n// then\nconst p = clax.threads\n  .read(id);");
  });

  it("colours_keywords_strings_templates_regular_expressions_numbers_literals_and_comments", () => {
    const runs = format("const n = 12 / 3; /* why */ let s = `a ${b ? \"}\" : '`'} c` + 'it\\'s'; // end\nif (!/[/]x/gi.test(s)) return null;");
    expect(of(runs, "kw")).toEqual(["const", "let", "if", "return"]);
    expect(of(runs, "str")).toEqual(["`a ${b ? \"}\" : '`'} c`", "'it\\'s'", "/[/]x/gi"]);
    expect(of(runs, "num")).toEqual(["12", "3", "null"]);
    expect(of(runs, "com")).toEqual(["/* why */", "// end"]);
  });

  it("reads_a_keywords_name_after_a_dot_as_a_property_and_a_slash_after_a_value_as_division", () => {
    const runs = format("await clax.db.delete(c, id); const r = (a + b) / 2 / n;");
    expect(of(runs, "kw")).toEqual(["await", "const"]);
    expect(of(runs, "str")).toEqual([]);
  });

  it("changes_only_white_space_whatever_it_is_given", () => {
    for (const src of [
      "", "   ", "}}}) ] ;;", "const s = 'never closed", "`open ${a + `", "a /* open", "x = a / b / c; y = /re", "{{{{{{", "if(a){b}else{c}",
      "const t = await clax.threads.read(\"01M89MTCEKQG1ZZ2CZ2ZHK2JAV\");\n\treturn { ok: true,\n\n\n files: files.map(f => ({ p: f.path })) }",
      "label: for (;;) { break label }  // trailing", "π = 3.14e-2; a?.b ?? c; x ??= {...y, 'k': [1,2,[3]]}",
    ]) expect(squeeze(text(format(src)))).toBe(squeeze(src));
  });
});
