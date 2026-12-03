//! `lib.js`, the pack's library (Pack API reference, sections 8.1, 8.3
//! and 8.4): parsed as a module and never run, its exports, and the
//! transform that makes of it the module a library service loads.
//!
//! The text is parsed by oxc's parser, the one the sandbox's body check
//! uses, as an ECMAScript module. Nothing here runs it.

use crate::refusal::{Code, Fail, Place, Step};
use clax_surface::json::quoted;
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportNamedDeclaration, Expression, ForStatementInit,
    ForStatementLeft, ModuleExportName, NumericLiteral, Statement, StringLiteral, UnaryExpression,
    UnaryOperator, VariableDeclaration, VariableDeclarationKind, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use std::collections::BTreeMap;

/// The globals a library may not declare a top-level binding of: `JSON`,
/// which the page's call line uses (section 8.11), and `clax`, which a
/// library is given.
pub const SHADOWED: &[&str] = &["JSON", "clax"];

/// One static export of a library: an operation's name below its
/// surface, bound to a top-level `async function`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Export {
    /// The local name of the `async function` the export is bound to:
    /// `listColumns` for `export { listColumns as "columns.list" }`.
    pub local: String,
    /// The line of the export, from 1.
    pub line: usize,
}

/// A library that parses as a module and uses no module syntax section
/// 8.3 refuses: its exports, and its text with the export syntax
/// blanked (S′ of section 8.4).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Library {
    exports: BTreeMap<String, Export>,
    stripped: String,
}

impl Library {
    /// The exports, by export name (an operation's name below its
    /// surface, `columns.list`).
    #[must_use]
    pub fn exports(&self) -> &BTreeMap<String, Export> {
        &self.exports
    }

    /// The local name of the `async function` the export named `op` is
    /// bound to, when there is one.
    #[must_use]
    pub fn local(&self, op: &str) -> Option<&str> {
        self.exports.get(op).map(|e| e.local.as_str())
    }

    /// S′ (section 8.4, step 2): the text with every export's syntax
    /// replaced by spaces, byte for byte, its line feeds kept. Line `N`
    /// of it is line `N` of `lib.js`.
    #[must_use]
    pub fn stripped(&self) -> &str {
        &self.stripped
    }

    /// The module the clax's own page runs the library as (section
    /// 8.11): [`page_module`] of S′ and the exports.
    #[must_use]
    pub fn page_module(&self) -> String {
        page_module(&self.stripped, &self.exports)
    }

    /// The module a library service loads (section 8.4): [`service_module`]
    /// of S′ and the exports.
    #[must_use]
    pub fn service_module(&self) -> String {
        service_module(&self.stripped, &self.exports)
    }
}

/// The module a library service loads as `packs/<pack>/lib.js` (section
/// 8.4), from S′ (`stripped`) and the exports: S′, a line feed, and a
/// default export, an object with no prototype mapping each export's name
/// to the function it is bound to:
///
/// ```js
/// <S′>
/// export default { __proto__: null, "cards": cards, "columns.list": listColumns };
/// ```
///
/// Line N of `lib.js` is line N of the module. The module is evaluated
/// once in its service, so its top level runs once while the service
/// lives; a default export is the one export no binding of the library
/// can collide with, and string export names, which not every engine
/// takes, are not needed.
#[must_use]
pub fn service_module(stripped: &str, exports: &BTreeMap<String, Export>) -> String {
    let table: Vec<String> = exports
        .iter()
        .map(|(name, e)| {
            // An export name is an operation's name, a JSON string literal
            // a JavaScript one.
            format!(
                "{}: {}",
                serde_json::to_string(name).unwrap_or_default(),
                e.local
            )
        })
        .collect();
    format!(
        "{stripped}\nexport default {{ __proto__: null, {} }};\n",
        table.join(", ")
    )
}

/// What the page module's default export starts with, before S′ (its
/// line 1): an async function whose one parameter is `clax`.
pub const MODULE_PREFIX: &str = "export default async function (clax) { ";

/// The module the clax's own page imports to run one call of the
/// library (section 8.11), from S′ (`stripped`) and the exports: a
/// default export, `async function (clax)`, whose body is S′ and a call
/// line that runs the operation named by the function's second
/// argument with the arguments its third holds:
///
/// ```js
/// export default async function (clax) { <S′ line 1>
/// <S′ lines 2…>
/// switch (arguments[1]) { case "cards": return await cards(...arguments[2]); … }
/// throw new TypeError("no library operation " + arguments[1]);
/// }
/// ```
///
/// - Each call runs the function anew, so the library's top level is
///   fresh for every call, as in a sandbox, and its `clax` is the
///   call's own parameter, which no other call shares.
/// - The function body is the sandbox's body (section 8.4) but for the
///   first line's prefix and the call line: line N of `lib.js` is line N
///   of the module.
/// - `arguments` cannot be bound in strict code, so the call line uses no
///   name the library could shadow but the exports' own; the operation's
///   name is compared, never looked up on an object, so no inherited
///   property answers one.
#[must_use]
pub fn page_module(stripped: &str, exports: &BTreeMap<String, Export>) -> String {
    let mut call = String::from("switch (arguments[1]) {");
    for (name, e) in exports {
        // An export name is an operation's name, a JSON string literal
        // is a JavaScript one.
        let quoted = serde_json::to_string(name).unwrap_or_default();
        call.push_str(&format!(
            " case {quoted}: return await {}(...arguments[2]);",
            e.local
        ));
    }
    call.push_str(" }");
    format!(
        "{MODULE_PREFIX}{stripped}\n{call}\nthrow new TypeError(\"no library operation \" + arguments[1]);\n}}\n"
    )
}

/// S′ of `text` (section 8.4, step 2), when `text` is a library that
/// [`read_library`] takes.
///
/// # Errors
/// What [`read_library`] refuses.
pub fn strip_exports(text: &str) -> Result<String, Fail> {
    read_library(text).map(|l| l.stripped)
}

/// The line of the byte at `offset` of `text`, from 1.
fn line_at(text: &str, offset: usize) -> usize {
    1 + text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

/// The early errors of strict code that the parser leaves to later
/// analysis and an engine refuses when it compiles the body: a `with`
/// statement, `delete` of a plain name, a legacy octal or a decimal
/// with a leading zero (`010`, `08`), and a legacy octal escape in a
/// string (`"\01"`, `"\8"`). Each at the byte it starts at.
struct Strict<'s> {
    text: &'s str,
    found: Vec<(u32, &'static str)>,
}

/// Whether the raw text of a string literal holds an escape strict code
/// refuses: `\0` before a digit, or `\1` to `\9`.
fn octal_escape(raw: &str) -> bool {
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            continue;
        }
        match chars.next() {
            Some('1'..='9') => return true,
            Some('0') if chars.peek().is_some_and(char::is_ascii_digit) => return true,
            _ => {}
        }
    }
    false
}

impl<'a> Visit<'a> for Strict<'_> {
    fn visit_with_statement(&mut self, it: &WithStatement<'a>) {
        self.found
            .push((it.span.start, "`with` is not allowed in strict mode code"));
        walk::walk_with_statement(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::Delete && matches!(it.argument, Expression::Identifier(_))
        {
            self.found.push((
                it.span.start,
                "`delete` of a plain name is not allowed in strict mode code",
            ));
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_numeric_literal(&mut self, it: &NumericLiteral<'a>) {
        let raw = self
            .text
            .get(it.span.start as usize..it.span.end as usize)
            .unwrap_or("");
        let mut b = raw.bytes();
        if b.next() == Some(b'0') && b.next().is_some_and(|c| c.is_ascii_digit()) {
            self.found.push((
                it.span.start,
                "a number with a leading zero (a legacy octal literal) is not allowed in strict mode code",
            ));
        }
    }

    fn visit_string_literal(&mut self, it: &StringLiteral<'a>) {
        let raw = self
            .text
            .get(it.span.start as usize..it.span.end as usize)
            .unwrap_or("");
        if octal_escape(raw) {
            self.found.push((
                it.span.start,
                "an octal escape sequence is not allowed in strict mode code",
            ));
        }
    }
}

/// A refusal of module syntax 8.3 refuses, at the byte `offset`.
struct Refused {
    offset: usize,
    message: String,
}

/// The names a top-level statement binds in the module's scope: what it
/// declares, and every `var` inside it that is not inside a function.
fn bound<'a>(stmt: &'a Statement<'a>, top: bool, out: &mut Vec<(&'a str, usize)>) {
    let pattern = |p: &'a BindingPattern<'a>, out: &mut Vec<(&'a str, usize)>| {
        for id in p.get_binding_identifiers() {
            out.push((id.name.as_str(), id.span.start as usize));
        }
    };
    let vars = |d: &'a VariableDeclaration<'a>, out: &mut Vec<(&'a str, usize)>| {
        if top || d.kind == VariableDeclarationKind::Var {
            for decl in &d.declarations {
                pattern(&decl.id, out);
            }
        }
    };
    match stmt {
        Statement::VariableDeclaration(d) => vars(d, out),
        Statement::FunctionDeclaration(f) if top => {
            if let Some(id) = &f.id {
                out.push((id.name.as_str(), id.span.start as usize));
            }
        }
        Statement::ClassDeclaration(c) if top => {
            if let Some(id) = &c.id {
                out.push((id.name.as_str(), id.span.start as usize));
            }
        }
        Statement::ExportNamedDeclaration(e) if top => match &e.declaration {
            Some(Declaration::VariableDeclaration(d)) => vars(d, out),
            Some(Declaration::FunctionDeclaration(f)) => {
                if let Some(id) = &f.id {
                    out.push((id.name.as_str(), id.span.start as usize));
                }
            }
            Some(Declaration::ClassDeclaration(c)) => {
                if let Some(id) = &c.id {
                    out.push((id.name.as_str(), id.span.start as usize));
                }
            }
            _ => {}
        },
        Statement::BlockStatement(b) => b.body.iter().for_each(|s| bound(s, false, out)),
        Statement::IfStatement(s) => {
            bound(&s.consequent, false, out);
            if let Some(a) = &s.alternate {
                bound(a, false, out);
            }
        }
        Statement::ForStatement(s) => {
            if let Some(ForStatementInit::VariableDeclaration(d)) = &s.init
                && d.kind == VariableDeclarationKind::Var
            {
                d.declarations.iter().for_each(|x| pattern(&x.id, out));
            }
            bound(&s.body, false, out);
        }
        Statement::ForInStatement(s) => {
            if let ForStatementLeft::VariableDeclaration(d) = &s.left
                && d.kind == VariableDeclarationKind::Var
            {
                d.declarations.iter().for_each(|x| pattern(&x.id, out));
            }
            bound(&s.body, false, out);
        }
        Statement::ForOfStatement(s) => {
            if let ForStatementLeft::VariableDeclaration(d) = &s.left
                && d.kind == VariableDeclarationKind::Var
            {
                d.declarations.iter().for_each(|x| pattern(&x.id, out));
            }
            bound(&s.body, false, out);
        }
        Statement::WhileStatement(s) => bound(&s.body, false, out),
        Statement::DoWhileStatement(s) => bound(&s.body, false, out),
        Statement::LabeledStatement(s) => bound(&s.body, false, out),
        Statement::TryStatement(s) => {
            s.block.body.iter().for_each(|x| bound(x, false, out));
            if let Some(h) = &s.handler {
                h.body.body.iter().for_each(|x| bound(x, false, out));
            }
            if let Some(f) = &s.finalizer {
                f.body.iter().for_each(|x| bound(x, false, out));
            }
        }
        Statement::SwitchStatement(s) => {
            for case in &s.cases {
                case.consequent.iter().for_each(|x| bound(x, false, out));
            }
        }
        _ => {}
    }
}

/// What an `export` declaration exports, or why 8.3 refuses it.
fn exported_declaration<'a>(e: &'a ExportNamedDeclaration<'a>) -> Result<Option<&'a str>, String> {
    let Some(decl) = &e.declaration else {
        return Ok(None);
    };
    match decl {
        Declaration::FunctionDeclaration(f) if f.r#async && !f.generator => {
            Ok(f.id.as_ref().map(|id| id.name.as_str()))
        }
        Declaration::FunctionDeclaration(f) if f.generator && f.r#async => Err(
            "an exported async generator (`export async function*`): an operation is exported as an `async function`".into(),
        ),
        Declaration::FunctionDeclaration(_) => Err(
            "an exported function that is not `async` (`export function`): an operation is exported as an `async function`".into(),
        ),
        Declaration::VariableDeclaration(d) => Err(format!(
            "`export {}`: an operation is exported as an `async function` declaration, never as a variable",
            match d.kind {
                VariableDeclarationKind::Var => "var",
                VariableDeclarationKind::Let => "let",
                VariableDeclarationKind::Const => "const",
                VariableDeclarationKind::Using => "using",
                VariableDeclarationKind::AwaitUsing => "await using",
            }
        )),
        Declaration::ClassDeclaration(_) => Err(
            "`export class`: an operation is exported as an `async function` declaration".into(),
        ),
        _ => Err("an export a library does not take: an operation is exported as an `async function` declaration".into()),
    }
}

/// The name of an export's local binding, as written.
fn export_name(name: &ModuleExportName<'_>) -> String {
    name.name().to_string()
}

/// Reads `lib.js`'s text: it parses as an ECMAScript module (strict,
/// top-level `await` allowed: `library_syntax`, step `E5`), and uses no
/// module syntax section 8.3 refuses (`library_module`, `E6`): an
/// import of any form, `export default`, a re-export, an export that is
/// not an `async function` declaration or a clause naming one, a
/// top-level binding named `JSON` or `clax`, a hashbang, an HTML-like
/// comment. Each refusal names the line of the first such construct.
///
/// oxc's parser, and the walks of its tree here, recurse once for each
/// level of nesting with no bound of their own, so natively they run on
/// a thread whose stack is sized from the text
/// ([`clax_stack::javascript`]) and cannot overflow; a text whose stack
/// the system will not reserve is refused `too_large` at step `E5`, and
/// never read on the caller's stack. On wasm32 (the hosted Worker), which
/// has no threads, they run in the checker module, in an instance of its
/// own ([`clax_stack::apart`]): a text too deep for it is refused
/// `too_large` at `E5` the same way, and the Worker's own module never
/// parses it.
///
/// # Errors
/// The refusal, at its line.
pub fn read_library(text: &str) -> Result<Library, Fail> {
    #[cfg(not(target_arch = "wasm32"))]
    let answer = clax_stack::on_stack(clax_stack::javascript(text), || read_library_here(text));
    #[cfg(target_arch = "wasm32")]
    let answer =
        clax_stack::apart("read_library", text).map(|json| library_answer_from_json(&json));
    answer.unwrap_or_else(|refused| Err(unread(&refused)))
}

/// The refusal of a `lib.js` whose parse was refused, or ended without an
/// answer ([`clax_stack::Refused`]).
fn unread(refused: &clax_stack::Refused) -> Fail {
    Fail::new(
        Step::E5,
        Code::TooLarge,
        Place::Whole,
        format!("`lib.js` cannot be read: {refused}"),
    )
}

/// [`read_library`]'s answer for `text` as JSON, read on the stack it is
/// called on: the checker module's export (crates/clax-checker), which
/// the Worker runs in an instance of its own.
#[must_use]
pub fn read_library_json(text: &str) -> String {
    serde_json::to_string(&read_library_here(text)).unwrap_or_default()
}

/// The answer [`read_library_json`] wrote; text that is not one is the
/// refusal of a `lib.js` that could not be read.
pub fn library_answer_from_json(json: &str) -> Result<Library, Fail> {
    serde_json::from_str(json).unwrap_or_else(|e| {
        Err(unread(&clax_stack::Refused {
            stack: 0,
            message: format!("the checker's answer does not read: {e}"),
        }))
    })
}

/// [`read_library`], on the stack it is called on.
pub(crate) fn read_library_here(text: &str) -> Result<Library, Fail> {
    let allocator = oxc_allocator::Allocator::default();
    let options = oxc_parser::ParseOptions {
        allow_return_outside_function: false,
        ..oxc_parser::ParseOptions::default()
    };
    let parsed = oxc_parser::Parser::new(&allocator, text, oxc_span::SourceType::mjs())
        .with_options(options)
        .with_config(oxc_parser::config::TokensParserConfig)
        .parse();
    let syntax = |line: usize, message: String| {
        Fail::new(
            Step::E5,
            Code::LibrarySyntax,
            Place::Line(line),
            format!("`lib.js` does not parse as a module: {message}"),
        )
    };
    // `<!--` in an expression: a module reads it as `<`, `!`, `--`, the
    // script of section 8.4 as the start of a comment. Found as the
    // module's tokens, so never in a string, a template, a regular
    // expression or a comment. (oxc refuses `<!--` at a line's start in a
    // module itself, and a `-->` there is a syntax error in a module.)
    for token in &parsed.tokens {
        let at = token.start() as usize;
        if token.kind() == oxc_parser::Kind::LAngle && text[at..].starts_with("<!--") {
            return Err(Fail::new(
                Step::E6,
                Code::LibraryModule,
                Place::Line(line_at(text, at)),
                "`lib.js` uses module syntax a library may not: `<!--`, which a module reads as operators and the script a library runs as the start of a comment",
            ));
        }
    }
    if let Some(d) = parsed.diagnostics.first() {
        // Where the parser found the mistake: the last place a
        // diagnostic names (a name exported twice, where it is again).
        let offset = d
            .labels
            .iter()
            .map(|l| l.offset() as usize)
            .max()
            .unwrap_or(0);
        // oxc refuses an HTML-like comment in a module itself; 8.3 calls
        // it module syntax a library may not use.
        if let Some(html) = parsed.diagnostics.iter().find(|d| {
            d.message
                .contains("HTML comments are not allowed in modules")
        }) {
            let at = html.labels.first().map_or(0, |l| l.offset() as usize);
            return Err(Fail::new(
                Step::E6,
                Code::LibraryModule,
                Place::Line(line_at(text, at)),
                "`lib.js` uses module syntax a library may not: an HTML-like comment (`<!--`, or `-->` at a line's start), which a module does not take and the script a library runs reads as a comment",
            ));
        }
        return Err(syntax(line_at(text, offset), d.message.to_string()));
    }
    if parsed.panicked {
        return Err(syntax(1, "the parser stopped".into()));
    }
    let program = &parsed.program;
    let mut strict = Strict {
        text,
        found: Vec::new(),
    };
    strict.visit_program(program);
    if let Some((offset, message)) = strict.found.iter().min_by_key(|(o, _)| *o) {
        return Err(syntax(
            line_at(text, *offset as usize),
            (*message).to_string(),
        ));
    }

    let mut refused: Vec<Refused> = Vec::new();
    let mut refuse = |offset: u32, message: String| {
        refused.push(Refused {
            offset: offset as usize,
            message,
        });
    };
    if let Some(h) = &program.hashbang {
        refuse(
            h.span.start,
            "a hashbang line (`#!…`): a library is not a program to run".into(),
        );
    }
    for i in &parsed.module_record.dynamic_imports {
        refuse(i.span.start, "`import(…)`: a library loads nothing".into());
    }
    for span in &parsed.module_record.import_metas {
        refuse(span.start, "`import.meta`: a library loads nothing".into());
    }

    // Blanked ranges, the exports, and the top-level async functions.
    let mut blank: Vec<(usize, usize)> = Vec::new();
    let mut exports: Vec<(String, String, u32)> = Vec::new();
    let mut clauses: Vec<(String, String, u32)> = Vec::new();
    let mut async_fns: Vec<&str> = Vec::new();
    let mut names: Vec<(&str, usize)> = Vec::new();
    for stmt in &program.body {
        bound(stmt, true, &mut names);
        let start = stmt.span().start;
        match stmt {
            Statement::ImportDeclaration(_) => {
                refuse(
                    start,
                    "an `import` declaration: a library loads nothing".into(),
                );
            }
            Statement::ExportDefaultDeclaration(_) => {
                refuse(
                    start,
                    "`export default`: each operation is a named export, its name below the surface".into(),
                );
            }
            Statement::ExportAllDeclaration(_) => {
                refuse(
                    start,
                    "a re-export (`export * from`): a library loads nothing".into(),
                );
            }
            Statement::FunctionDeclaration(f) if f.r#async && !f.generator => {
                if let Some(id) = &f.id {
                    async_fns.push(id.name.as_str());
                }
            }
            Statement::ExportNamedDeclaration(e) => {
                if e.source.is_some() {
                    refuse(
                        start,
                        "a re-export (`export { … } from`): a library loads nothing".into(),
                    );
                    continue;
                }
                match exported_declaration(e) {
                    Err(m) => refuse(start, m),
                    Ok(Some(name)) => {
                        async_fns.push(name);
                        exports.push((name.to_string(), name.to_string(), start));
                        let decl_start = e.declaration.as_ref().map_or(start, |d| d.span().start);
                        blank.push((start as usize, decl_start as usize));
                    }
                    Ok(None) => {
                        for s in &e.specifiers {
                            let exported = export_name(&s.exported);
                            if exported == "default" {
                                refuse(
                                    s.span.start,
                                    "`export { … as default }`, an `export default`: each operation is a named export, its name below the surface".into(),
                                );
                            }
                            clauses.push((exported, export_name(&s.local), s.span.start));
                        }
                        blank.push((start as usize, e.span.end as usize));
                    }
                }
            }
            _ => {}
        }
    }
    for (name, offset) in &names {
        if SHADOWED.contains(name) {
            refuse(
                *offset as u32,
                format!(
                    "a top-level binding named `{name}`: a library uses the global `JSON` and is given `clax`, and declares neither"
                ),
            );
        }
    }
    for (_, local, offset) in &clauses {
        if !async_fns.contains(&local.as_str()) {
            refuse(
                *offset,
                format!(
                    "the export clause names `{}`, which is not a top-level `async function` declaration: an operation is exported as one",
                    quoted(local)
                ),
            );
        }
    }
    if let Some(first) = refused.iter().min_by_key(|r| r.offset) {
        return Err(Fail::new(
            Step::E6,
            Code::LibraryModule,
            Place::Line(line_at(text, first.offset)),
            format!(
                "`lib.js` uses module syntax a library may not: {}",
                first.message
            ),
        ));
    }

    // A function an export is bound to is declared once: a module that
    // declares a name twice at the top level does not compile, which
    // the parser leaves to later analysis.
    let mut out = BTreeMap::new();
    for (exported, local, offset) in exports.into_iter().chain(clauses) {
        if let Some((_, again)) = names.iter().filter(|(n, _)| *n == local).nth(1) {
            return Err(syntax(
                line_at(text, *again),
                format!("`{}` is declared twice at the top level", quoted(&local)),
            ));
        }
        out.insert(
            exported,
            Export {
                local,
                line: line_at(text, offset as usize),
            },
        );
    }

    let mut bytes = text.as_bytes().to_vec();
    for (from, to) in blank {
        for b in &mut bytes[from..to.min(text.len())] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    // Every byte of each range is replaced, and each range starts and
    // ends at a character's boundary: the text stays UTF-8.
    let stripped = String::from_utf8(bytes).unwrap_or_default();
    Ok(Library {
        exports: out,
        stripped,
    })
}
