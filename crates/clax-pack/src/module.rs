//! One module of a pack (a `.js` file; Pack API reference, sections 5.1
//! to 5.4): parsed as an ECMAScript module and never run, its imports,
//! its exports, and its text with the import and export syntax blanked.
//!
//! The text is parsed by oxc's parser, the one the sandbox's body check
//! uses, as an ECMAScript module. Nothing here runs it, and nothing here
//! knows the module's path: whether its imports resolve, and which
//! exports its place allows, are [`crate::library`]'s.

use crate::refusal::{Code, Fail, Place, Step};
use clax_surface::json::quoted;
use oxc_ast::ast::{
    BindingPattern, Declaration, ExportNamedDeclaration, Expression, ForStatementInit,
    ForStatementLeft, ImportDeclaration, ImportDeclarationSpecifier, ModuleExportName,
    NumericLiteral, Statement, StringLiteral, UnaryExpression, UnaryOperator, VariableDeclaration,
    VariableDeclarationKind, WithStatement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use std::collections::BTreeMap;

/// The globals a module may not declare a top-level binding of: `JSON`,
/// which the libraries' runtimes use beside a library's code, and
/// `clax`, which a library is given.
pub const SHADOWED: &[&str] = &["JSON", "clax"];

/// The prefix of the names the page's module of a pack gives its own
/// bindings (section 6.1): a module declares no top-level binding that
/// starts with it.
pub const RESERVED_PREFIX: &str = "__clax";

/// What a module's top-level binding is, as an export names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    /// An `async function` declaration (not a generator).
    AsyncFunction,
    /// Any other function declaration: plain, generator or async
    /// generator.
    Function,
    Class,
    Const,
    Let,
    Var,
    /// A binding an `import` makes.
    Import,
    /// No top-level binding of the module: an export clause naming one
    /// that is not declared.
    Unbound,
}

impl Kind {
    /// The binding as a message names it.
    #[must_use]
    pub fn what(self) -> &'static str {
        match self {
            Kind::AsyncFunction => "an `async function` declaration",
            Kind::Function => "a function declaration that is not `async`, or a generator",
            Kind::Class => "a `class` declaration",
            Kind::Const => "a `const` declaration",
            Kind::Let => "a `let` declaration",
            Kind::Var => "a `var` declaration",
            Kind::Import => "an imported binding",
            Kind::Unbound => "no top-level declaration of the module",
        }
    }
}

/// One static export of a module.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Export {
    /// The local name of the binding it exports: `listColumns` for
    /// `export { listColumns as "columns.list" }`.
    pub local: String,
    /// What that binding is.
    pub kind: Kind,
    /// The line of the export, from 1.
    pub line: usize,
}

/// What an `import` declaration binds.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Bindings {
    /// Nothing: `import "./x.js"`, `import {} from "./x.js"`.
    None,
    /// Named exports of the module it imports, each as `(imported,
    /// local)`: `import { a, b as c } from "./x.js"`.
    Named(Vec<(String, String)>),
    /// Every export of the module it imports, as one object:
    /// `import * as ns from "./x.js"`.
    Namespace(String),
}

/// One `import` declaration of a module.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Import {
    /// The module specifier, as written (`./columns.js`).
    pub specifier: String,
    /// The line of the declaration, from 1.
    pub line: usize,
    pub bindings: Bindings,
}

/// A module that parses as an ECMAScript module and uses no syntax
/// section 5.4 refuses: its imports, its exports, and its text with every
/// import declaration and the export syntax blanked.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Module {
    imports: Vec<Import>,
    exports: BTreeMap<String, Export>,
    stripped: String,
}

impl Module {
    /// Its `import` declarations, in the order written.
    #[must_use]
    pub fn imports(&self) -> &[Import] {
        &self.imports
    }

    /// Its exports, by export name.
    #[must_use]
    pub fn exports(&self) -> &BTreeMap<String, Export> {
        &self.exports
    }

    /// The local name of the binding the export named `name` exports,
    /// when there is one.
    #[must_use]
    pub fn local(&self, name: &str) -> Option<&str> {
        self.exports.get(name).map(|e| e.local.as_str())
    }

    /// Its text with every import declaration, and every export's syntax,
    /// replaced by spaces, byte for byte, its line feeds kept (section
    /// 6.1): line `N` of it is line `N` of the module.
    #[must_use]
    pub fn stripped(&self) -> &str {
        &self.stripped
    }
}

/// The line of the byte at `offset` of `text`, from 1.
fn line_at(text: &str, offset: usize) -> usize {
    1 + text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
}

/// The early errors of strict code that the parser leaves to later
/// analysis and an engine refuses when it compiles the module: a `with`
/// statement, `delete` of a plain name, a legacy octal or a decimal with
/// a leading zero (`010`, `08`), and a legacy octal escape in a string
/// (`"\01"`, `"\8"`). Each at the byte it starts at.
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

/// A refusal of syntax section 5.4 refuses, at the byte `offset`, with
/// its code.
struct Refused {
    offset: usize,
    code: Code,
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
        Statement::ImportDeclaration(i) if top => {
            for s in i.specifiers.iter().flatten() {
                let local = s.local();
                out.push((local.name.as_str(), local.span.start as usize));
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

/// What the bindings a declaration makes are, by name.
fn declared<'a>(d: &'a Declaration<'a>, out: &mut BTreeMap<&'a str, Kind>) {
    match d {
        Declaration::VariableDeclaration(v) => {
            let kind = match v.kind {
                VariableDeclarationKind::Const => Kind::Const,
                VariableDeclarationKind::Var => Kind::Var,
                _ => Kind::Let,
            };
            for decl in &v.declarations {
                for id in decl.id.get_binding_identifiers() {
                    out.entry(id.name.as_str()).or_insert(kind);
                }
            }
        }
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                let kind = if f.r#async && !f.generator {
                    Kind::AsyncFunction
                } else {
                    Kind::Function
                };
                out.entry(id.name.as_str()).or_insert(kind);
            }
        }
        Declaration::ClassDeclaration(c) => {
            if let Some(id) = &c.id {
                out.entry(id.name.as_str()).or_insert(Kind::Class);
            }
        }
        _ => {}
    }
}

/// What each top-level declaration of a statement binds, by name.
fn kinds_of<'a>(stmt: &'a Statement<'a>, out: &mut BTreeMap<&'a str, Kind>) {
    match stmt {
        Statement::ExportNamedDeclaration(e) => {
            if let Some(d) = &e.declaration {
                declared(d, out);
            }
        }
        Statement::ImportDeclaration(i) => {
            for s in i.specifiers.iter().flatten() {
                out.entry(s.local().name.as_str()).or_insert(Kind::Import);
            }
        }
        _ => {
            if let Some(d) = stmt.as_declaration() {
                declared(d, out);
            }
        }
    }
}

/// The name of an export's or an import's binding, as written.
fn export_name(name: &ModuleExportName<'_>) -> String {
    name.name().to_string()
}

/// What an `import` declaration binds, or why section 5.4 refuses it.
fn import_bindings(i: &ImportDeclaration<'_>) -> Result<Bindings, String> {
    if i.phase.is_some() {
        return Err(
            "an import with a phase (`import defer`, `import source`): a module imports another module's bindings, and nothing else"
                .into(),
        );
    }
    if i.with_clause.is_some() {
        return Err(
            "an import with attributes (`with { … }`): a module imports another module of its pack, which needs none"
                .into(),
        );
    }
    let Some(specifiers) = &i.specifiers else {
        return Ok(Bindings::None);
    };
    let mut named = Vec::new();
    for s in specifiers {
        match s {
            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                let imported = export_name(&s.imported);
                if imported == "default" {
                    return Err(
                        "an import of `default`: a module has no default export; import its named exports"
                            .into(),
                    );
                }
                named.push((imported, s.local.name.to_string()));
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                return Err(
                    "a default import (`import x from …`): a module has no default export; import its named exports (`import { x } from …`) or all of them (`import * as x from …`)"
                        .into(),
                );
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                return Ok(Bindings::Namespace(s.local.name.to_string()));
            }
        }
    }
    Ok(if named.is_empty() {
        Bindings::None
    } else {
        Bindings::Named(named)
    })
}

/// What an `export` declaration exports, or why section 5.4 refuses it:
/// its bindings' names, each with what it is.
fn exported_declaration<'a>(
    e: &'a ExportNamedDeclaration<'a>,
) -> Result<Vec<(&'a str, Kind)>, String> {
    let Some(decl) = &e.declaration else {
        return Ok(Vec::new());
    };
    match decl {
        Declaration::VariableDeclaration(d)
            if matches!(
                d.kind,
                VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
            ) =>
        {
            Err(
                "`export using`: a module exports `const`, `function` and `class` declarations"
                    .into(),
            )
        }
        Declaration::VariableDeclaration(_)
        | Declaration::FunctionDeclaration(_)
        | Declaration::ClassDeclaration(_) => {
            let mut kinds = BTreeMap::new();
            declared(decl, &mut kinds);
            Ok(kinds.into_iter().collect())
        }
        _ => Err(
            "an export a module does not take: a module exports `const`, `function` and `class` declarations"
                .into(),
        ),
    }
}

/// Reads a module's text: it parses as an ECMAScript module (strict,
/// top-level `await` allowed: `library_syntax`, step `E3`), and uses no
/// syntax section 5.4 refuses (step `E4`): `import(…)`
/// (`dynamic_import`), `import.meta` (`import_meta`), and
/// (`library_module`) a default import, an import with a phase or
/// attributes, `export default`, a re-export, a top-level binding named
/// `JSON` or `clax` or starting with `__clax`, a hashbang, an HTML-like
/// comment; and no name it imports or exports is declared twice at its
/// top level (`library_syntax`, `E3`). Each refusal names the line of the
/// first such construct. Where its imports lead and which of its exports
/// its place takes are not checked here.
///
/// oxc's parser, and the walks of its tree here, recurse once for each
/// level of nesting with no bound of their own, so natively they run on
/// a thread whose stack is sized from the text
/// ([`clax_stack::javascript`]) and cannot overflow; a text whose stack
/// the system will not reserve is refused `too_large` at step `E3`, and
/// never read on the caller's stack. On wasm32 (the hosted Worker), which
/// has no threads, they run in the checker module, in an instance of its
/// own ([`clax_stack::apart`]): a text too deep for it is refused
/// `too_large` at `E3` the same way, and the Worker's own module never
/// parses it.
///
/// # Errors
/// The refusal, at its line.
pub fn read_module(text: &str) -> Result<Module, Fail> {
    #[cfg(not(target_arch = "wasm32"))]
    let answer = clax_stack::on_stack(clax_stack::javascript(text), || read_module_here(text));
    #[cfg(target_arch = "wasm32")]
    let answer = clax_stack::apart("read_module", text).map(|json| module_answer_from_json(&json));
    answer.unwrap_or_else(|refused| Err(unread(&refused)))
}

/// The refusal of a module whose parse was refused, or ended without an
/// answer ([`clax_stack::Refused`]).
fn unread(refused: &clax_stack::Refused) -> Fail {
    Fail::new(
        Step::E3,
        Code::TooLarge,
        Place::Whole,
        format!("the module cannot be read: {refused}"),
    )
}

/// [`read_module`]'s answer for `text` as JSON, read on the stack it is
/// called on: the checker module's export (crates/clax-checker), which
/// the Worker runs in an instance of its own.
#[must_use]
pub fn read_module_json(text: &str) -> String {
    serde_json::to_string(&read_module_here(text)).unwrap_or_default()
}

/// The answer [`read_module_json`] wrote; text that is not one is the
/// refusal of a module that could not be read.
pub fn module_answer_from_json(json: &str) -> Result<Module, Fail> {
    serde_json::from_str(json).unwrap_or_else(|e| {
        Err(unread(&clax_stack::Refused {
            stack: 0,
            message: format!("the checker's answer does not read: {e}"),
        }))
    })
}

/// [`read_module`], on the stack it is called on.
pub(crate) fn read_module_here(text: &str) -> Result<Module, Fail> {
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
            Step::E3,
            Code::LibrarySyntax,
            Place::Line(line),
            format!("the module does not parse as an ECMAScript module: {message}"),
        )
    };
    let module_syntax = |line: usize, code: Code, message: &str| {
        Fail::new(
            Step::E4,
            code,
            Place::Line(line),
            format!("the module uses syntax a pack's module may not: {message}"),
        )
    };
    // `<!--` in an expression: a module reads it as `<`, `!`, `--`, a
    // script as the start of a comment. Found as the module's tokens, so
    // never in a string, a template, a regular expression or a comment.
    // (oxc refuses `<!--` at a line's start in a module itself, and a
    // `-->` there is a syntax error in a module.)
    for token in &parsed.tokens {
        let at = token.start() as usize;
        if token.kind() == oxc_parser::Kind::LAngle && text[at..].starts_with("<!--") {
            return Err(module_syntax(
                line_at(text, at),
                Code::LibraryModule,
                "`<!--`, which a module reads as operators and a script as the start of a comment",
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
        // oxc refuses an HTML-like comment in a module itself; section
        // 5.4 calls it syntax a module may not use.
        if let Some(html) = parsed.diagnostics.iter().find(|d| {
            d.message
                .contains("HTML comments are not allowed in modules")
        }) {
            let at = html.labels.first().map_or(0, |l| l.offset() as usize);
            return Err(module_syntax(
                line_at(text, at),
                Code::LibraryModule,
                "an HTML-like comment (`<!--`, or `-->` at a line's start), which a module does not take and a script reads as a comment",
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
    let mut refuse = |offset: u32, code: Code, message: String| {
        refused.push(Refused {
            offset: offset as usize,
            code,
            message,
        });
    };
    if let Some(h) = &program.hashbang {
        refuse(
            h.span.start,
            Code::LibraryModule,
            "a hashbang line (`#!…`): a module is not a program to run".into(),
        );
    }
    for i in &parsed.module_record.dynamic_imports {
        refuse(
            i.span.start,
            Code::DynamicImport,
            "`import(…)`: a module imports the modules of its pack with `import` declarations, and loads nothing at run time".into(),
        );
    }
    for span in &parsed.module_record.import_metas {
        refuse(
            span.start,
            Code::ImportMeta,
            "`import.meta`: a pack's module has no address of its own to read".into(),
        );
    }

    // Blanked ranges, the imports, the exports and what each top-level
    // name is.
    let mut blank: Vec<(usize, usize)> = Vec::new();
    let mut imports: Vec<Import> = Vec::new();
    let mut exports: Vec<(String, String, Option<Kind>, u32)> = Vec::new();
    let mut names: Vec<(&str, usize)> = Vec::new();
    let mut kinds: BTreeMap<&str, Kind> = BTreeMap::new();
    for stmt in &program.body {
        bound(stmt, true, &mut names);
        kinds_of(stmt, &mut kinds);
        let start = stmt.span().start;
        match stmt {
            Statement::ImportDeclaration(i) => {
                match import_bindings(i) {
                    Err(m) => refuse(start, Code::LibraryModule, m),
                    Ok(bindings) => imports.push(Import {
                        specifier: i.source.value.to_string(),
                        line: line_at(text, start as usize),
                        bindings,
                    }),
                }
                blank.push((start as usize, i.span.end as usize));
            }
            Statement::ExportDefaultDeclaration(_) => {
                refuse(
                    start,
                    Code::LibraryModule,
                    "`export default`: a module's exports are named".into(),
                );
            }
            Statement::ExportAllDeclaration(_) => {
                refuse(
                    start,
                    Code::LibraryModule,
                    "a re-export (`export * from`): a module exports its own declarations; import what it needs and export its own".into(),
                );
            }
            Statement::ExportNamedDeclaration(e) => {
                if e.source.is_some() {
                    refuse(
                        start,
                        Code::LibraryModule,
                        "a re-export (`export { … } from`): a module exports its own declarations; import what it needs and export its own".into(),
                    );
                    continue;
                }
                match exported_declaration(e) {
                    Err(m) => refuse(start, Code::LibraryModule, m),
                    Ok(declared) if e.declaration.is_some() => {
                        for (name, kind) in declared {
                            exports.push((name.to_string(), name.to_string(), Some(kind), start));
                        }
                        let decl_start = e.declaration.as_ref().map_or(start, |d| d.span().start);
                        blank.push((start as usize, decl_start as usize));
                    }
                    Ok(_) => {
                        for s in &e.specifiers {
                            let exported = export_name(&s.exported);
                            if exported == "default" {
                                refuse(
                                    s.span.start,
                                    Code::LibraryModule,
                                    "`export { … as default }`, an `export default`: a module's exports are named".into(),
                                );
                            }
                            exports.push((exported, export_name(&s.local), None, s.span.start));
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
                Code::LibraryModule,
                format!(
                    "a top-level binding named `{name}`: a library uses the global `JSON` and is given `clax`, and declares neither"
                ),
            );
        } else if name.starts_with(RESERVED_PREFIX) {
            refuse(
                *offset as u32,
                Code::LibraryModule,
                format!(
                    "a top-level binding named `{}`: names that start with `{RESERVED_PREFIX}` are the page module's own",
                    quoted(name)
                ),
            );
        }
    }
    if let Some(first) = refused.iter().min_by_key(|r| r.offset) {
        return Err(module_syntax(
            line_at(text, first.offset),
            first.code,
            &first.message,
        ));
    }

    // A binding an export or an import names is declared once: a module
    // that declares a name twice at the top level does not compile, which
    // the parser leaves to later analysis.
    let twice = |local: &str| names.iter().filter(|(n, _)| *n == local).nth(1);
    let imported = imports.iter().flat_map(|i| match &i.bindings {
        Bindings::None => Vec::new(),
        Bindings::Named(n) => n.iter().map(|(_, l)| l.clone()).collect(),
        Bindings::Namespace(l) => vec![l.clone()],
    });
    for local in exports.iter().map(|(_, l, _, _)| l.clone()).chain(imported) {
        if let Some((_, again)) = twice(&local) {
            return Err(syntax(
                line_at(text, *again),
                format!("`{}` is declared twice at the top level", quoted(&local)),
            ));
        }
    }
    let mut out = BTreeMap::new();
    for (exported, local, kind, offset) in exports {
        let kind = kind
            .or_else(|| kinds.get(local.as_str()).copied())
            .unwrap_or(Kind::Unbound);
        out.insert(
            exported,
            Export {
                local,
                kind,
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
    Ok(Module {
        imports,
        exports: out,
        stripped,
    })
}
