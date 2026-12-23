//! A pack's library (Pack API reference, sections 5 and 6.1): its
//! modules, how their imports resolve within the pack, the order they
//! run in, and the one module the clax's page loads of them.
//!
//! Imports stay within a pack: a module imports another module of its
//! own pack by a relative specifier (`./columns.js`, `../util.js`), and
//! never anything else. Another pack is reached only through the calls
//! `needs.packs` declares (section 6.6), never by importing its code.

use crate::module::{Bindings, Export, Kind, Module};
use crate::refusal::{Code, Fail, Place, Step};
use clax_surface::json::quoted;
use std::collections::{BTreeMap, BTreeSet};

/// The path of a pack's entry module, from its directory: its exports
/// are the pack's operations.
pub const ENTRY: &str = "lib.js";

/// What the page module of a pack starts with, before the first line of
/// `lib.js` (section 6.1): an async function whose one parameter is
/// `clax`.
pub const MODULE_PREFIX: &str = "export default async function (clax) { ";

/// Whether `path`, from a pack's directory, is a module's: a `.js` file.
#[must_use]
pub fn is_module(path: &str) -> bool {
    path.ends_with(".js")
}

/// Where an import's specifier leads from the module at `from` (both
/// from the pack's directory), among `modules`, the pack's modules: the
/// module's path, or the refusal's code and message (step `E5`).
///
/// - A URL (`https://…`, `node:fs`, `data:…`, `//host/…`) is
///   `import_url`.
/// - A specifier that starts with `/` resolves from the site's root,
///   outside the pack: `import_outside`.
/// - One that starts with neither `./` nor `../` is bare
///   (`import_bare`): a package or a name a loader would look up.
/// - Its segments after the module's own directory are taken as a path
///   is (`.` is the directory, `..` its parent); one that climbs above
///   the pack's directory is `import_outside`.
/// - What it names must be a module of the pack, its file named in full
///   (`./columns.js`, never `./columns`): else `missing_module`.
///
/// # Errors
/// The code and message of the refusal.
pub fn resolve(
    from: &str,
    specifier: &str,
    modules: &BTreeSet<String>,
) -> Result<String, (Code, String)> {
    let shown = quoted(specifier);
    let scheme = specifier.split_once(':').is_some_and(|(s, _)| {
        let mut b = s.bytes();
        b.next().is_some_and(|c| c.is_ascii_alphabetic())
            && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
    });
    if scheme || specifier.starts_with("//") {
        return Err((
            Code::ImportUrl,
            format!(
                "`{shown}` is a URL: a module imports only modules of its own pack, by a relative path (`./columns.js`)"
            ),
        ));
    }
    if specifier.starts_with('/') {
        return Err((
            Code::ImportOutside,
            format!(
                "`{shown}` resolves from the site's root, outside the pack: import a module of the pack by a path relative to this one (`./columns.js`)"
            ),
        ));
    }
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return Err((
            Code::ImportBare,
            format!(
                "`{shown}` is a bare specifier: a module imports only modules of its own pack, by a path that starts with `./` or `../`; another pack is reached through the calls `needs.packs` declares"
            ),
        ));
    }
    let mut at: Vec<&str> = from.split('/').collect();
    at.pop();
    for seg in specifier.split('/') {
        match seg {
            "." => {}
            ".." => {
                if at.pop().is_none() {
                    return Err((
                        Code::ImportOutside,
                        format!(
                            "`{shown}` climbs out of the pack's directory: a module imports only modules of its own pack; another pack is reached through the calls `needs.packs` declares"
                        ),
                    ));
                }
            }
            "" => {
                return Err((
                    Code::MissingModule,
                    format!(
                        "`{shown}` has an empty segment: name a module of the pack by its path (`./rules/wip.js`)"
                    ),
                ));
            }
            s => at.push(s),
        }
    }
    let path = at.join("/");
    if modules.contains(&path) {
        return Ok(path);
    }
    let hint = if is_module(&path) {
        String::new()
    } else {
        format!(" (a module is named with its `.js`: `{shown}.js`?)")
    };
    Err((
        Code::MissingModule,
        format!(
            "`{shown}` names `{}`, which is no module of the pack{hint}",
            quoted(&path)
        ),
    ))
}

/// Why section 5 refuses an export of the module at `path`, by its
/// export name and what it exports, when it does (step `E4`):
/// `lib.js` exports `async function` declarations alone (its
/// operations), every other module `const`, `function` and `class`
/// declarations of its own.
#[must_use]
pub fn export_refused(path: &str, name: &str, export: &Export) -> Option<String> {
    let entry = path == ENTRY;
    let ok = if entry {
        export.kind == Kind::AsyncFunction
    } else {
        matches!(
            export.kind,
            Kind::AsyncFunction | Kind::Function | Kind::Class | Kind::Const
        )
    };
    if ok {
        return None;
    }
    let what = export.kind.what();
    Some(if entry {
        format!(
            "`lib.js` exports `{}`, bound to {what}: an operation is exported as a top-level `async function` declaration of `lib.js`",
            quoted(name)
        )
    } else if matches!(export.kind, Kind::Let | Kind::Var) {
        format!(
            "the module exports `{}`, bound to {what}: an import is the value its module exported once its top level ran, so a module exports `const`, `function` and `class` declarations, never `let` or `var`",
            quoted(name)
        )
    } else {
        format!(
            "the module exports `{}`, bound to {what}: a module exports its own `const`, `function` and `class` declarations",
            quoted(name)
        )
    })
}

/// The first import of `module` (at `path`) whose specifier does not
/// lead to a module of `modules` (step `E5`), as a refusal at its line;
/// else the path each import leads to, in order.
///
/// # Errors
/// The refusal.
pub(crate) fn resolve_all(
    path: &str,
    module: &Module,
    modules: &BTreeSet<String>,
) -> Result<Vec<String>, Fail> {
    module
        .imports()
        .iter()
        .map(|i| {
            resolve(path, &i.specifier, modules)
                .map_err(|(code, message)| Fail::new(Step::E5, code, Place::Line(i.line), message))
        })
        .collect()
}

/// The first name an import of `module` takes that its module does not
/// export (step `E6`), as a refusal at the import's line: `to` is where
/// each import leads, and `read` the modules read without a refusal.
/// An import of a module not read is not checked.
pub(crate) fn unknown_import(
    module: &Module,
    to: &[String],
    read: &BTreeMap<String, Module>,
) -> Option<Fail> {
    for (i, target) in module.imports().iter().zip(to) {
        let (Bindings::Named(names), Some(other)) = (&i.bindings, read.get(target)) else {
            continue;
        };
        if let Some((imported, _)) = names
            .iter()
            .find(|(imported, _)| !other.exports().contains_key(imported))
        {
            let has: Vec<String> = other
                .exports()
                .keys()
                .map(|k| format!("`{}`", quoted(k)))
                .collect();
            let has = if has.is_empty() {
                "it exports nothing".to_string()
            } else {
                format!("it exports {}", has.join(", "))
            };
            return Some(Fail::new(
                Step::E6,
                Code::UnknownImport,
                Place::Line(i.line),
                format!(
                    "`{}` imports `{}`, which `{}` does not export: {has}",
                    quoted(&i.specifier),
                    quoted(imported),
                    quoted(target)
                ),
            ));
        }
    }
    None
}

/// The imports of a cycle among `edges` (each module's imports, where
/// they lead, in order): for each module whose import closes a cycle,
/// that import's index and the cycle's modules in order, from the module
/// the walk entered it by. The walk starts at [`ENTRY`] and then at each
/// module in path order, follows each module's imports in order, and
/// reports each module once (step `E7`).
pub(crate) fn cycles(
    edges: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, (usize, Vec<String>)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Open,
        Done,
    }
    let mut mark: BTreeMap<&str, Mark> = BTreeMap::new();
    let mut found: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
    let starts = std::iter::once(ENTRY).chain(edges.keys().map(String::as_str));
    for start in starts {
        if !edges.contains_key(start) || mark.contains_key(start) {
            continue;
        }
        // An explicit stack: each frame a module and the next import of
        // it to follow.
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        mark.insert(start, Mark::Open);
        while let Some((at, next)) = stack.last().copied() {
            let out = &edges[at];
            if next >= out.len() {
                mark.insert(at, Mark::Done);
                stack.pop();
                continue;
            }
            if let Some(top) = stack.last_mut() {
                top.1 += 1;
            }
            let to = out[next].as_str();
            match mark.get(to) {
                Some(Mark::Open) => {
                    if !found.contains_key(at) {
                        let from = stack.iter().position(|(m, _)| *m == to).unwrap_or(0);
                        let mut cycle: Vec<String> = stack[from..]
                            .iter()
                            .map(|(m, _)| (*m).to_string())
                            .collect();
                        cycle.push(to.to_string());
                        found.insert(at.to_string(), (next, cycle));
                    }
                }
                Some(Mark::Done) => {}
                None => {
                    if edges.contains_key(to) {
                        mark.insert(to, Mark::Open);
                        stack.push((to, 0));
                    }
                }
            }
        }
    }
    found
}

/// The modules [`ENTRY`] reaches through `edges`, itself included.
pub(crate) fn reached(edges: &BTreeMap<String, Vec<String>>) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![ENTRY.to_string()];
    while let Some(at) = todo.pop() {
        if seen.insert(at.clone()) {
            todo.extend(edges.get(&at).into_iter().flatten().cloned());
        }
    }
    seen
}

/// The order a pack's modules run in, as ECMAScript evaluates a module
/// graph with no cycle: each module after every module it imports, in
/// the order its imports are written, each once, [`ENTRY`] last.
fn evaluation_order(edges: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    let mut order = Vec::new();
    let mut stack: Vec<(&str, usize)> = vec![(ENTRY, 0)];
    let mut open: BTreeSet<&str> = BTreeSet::from([ENTRY]);
    while let Some((at, next)) = stack.last().copied() {
        let out = edges.get(at).map_or(&[][..], Vec::as_slice);
        if next >= out.len() {
            stack.pop();
            open.remove(at);
            if done.insert(at) {
                order.push(at.to_string());
            }
            continue;
        }
        if let Some(top) = stack.last_mut() {
            top.1 += 1;
        }
        let to = out[next].as_str();
        if !done.contains(to) && !open.contains(to) {
            open.insert(to);
            stack.push((to, 0));
        }
    }
    order
}

/// A pack's library: `lib.js` and every module it imports, directly or
/// through others, each read without a refusal, none unused, with no
/// cycle among them. Only [`crate::check`] makes one, of a valid pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Library {
    modules: BTreeMap<String, Module>,
    /// Where each module's imports lead, in order.
    edges: BTreeMap<String, Vec<String>>,
    /// The modules in the order they run, [`ENTRY`] last.
    order: Vec<String>,
}

/// Where one module of a pack is in its page module: its first line
/// there, and how many lines it has.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModuleLines {
    /// Its path from the pack's directory.
    pub path: String,
    /// The page module's line that is its line 1.
    pub line: usize,
    /// Its lines: its line `n` is the page module's line `line + n - 1`.
    pub lines: usize,
}

/// The module the clax's page loads of a pack (section 6.1): its text,
/// and where each of the pack's modules is in it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PageModule {
    pub text: String,
    /// Each module of the library, `lib.js` first, then in the order
    /// they run.
    pub modules: Vec<ModuleLines>,
}

impl Library {
    /// The library of `modules`, every module of a pack, each with where
    /// its imports lead (`edges`), once the checks of section 9's row
    /// `E` passed.
    pub(crate) fn new(
        modules: BTreeMap<String, Module>,
        edges: BTreeMap<String, Vec<String>>,
    ) -> Library {
        let order = evaluation_order(&edges);
        Library {
            modules,
            edges,
            order,
        }
    }

    /// Every module, by path from the pack's directory.
    #[must_use]
    pub fn modules(&self) -> &BTreeMap<String, Module> {
        &self.modules
    }

    /// The modules in the order they run, `lib.js` last.
    #[must_use]
    pub fn order(&self) -> &[String] {
        &self.order
    }

    /// Where the imports of the module at `path` lead, in order.
    #[must_use]
    pub fn imports_of(&self, path: &str) -> &[String] {
        self.edges.get(path).map_or(&[], Vec::as_slice)
    }

    /// `lib.js`'s exports, the pack's operations, by name below the
    /// surface.
    #[must_use]
    pub fn exports(&self) -> &BTreeMap<String, Export> {
        static NONE: BTreeMap<String, Export> = BTreeMap::new();
        self.modules.get(ENTRY).map_or(&NONE, Module::exports)
    }

    /// The local name of the `async function` the operation `op` (its
    /// name below the surface) is bound to in `lib.js`.
    #[must_use]
    pub fn local(&self, op: &str) -> Option<&str> {
        self.modules.get(ENTRY).and_then(|m| m.local(op))
    }

    /// The module the clax's own page runs the library as (section 6.1):
    /// one async function whose parameter is `clax`, which runs every
    /// module of the pack and then one operation of `lib.js`:
    ///
    /// ```js
    /// export default async function (clax) { const __claxM1 = await __claxModule1(); const { ["wipLimit"]: wipLimit } = __claxM1; <lib.js line 1>
    /// <lib.js lines 2…>
    /// switch (arguments[1]) { case "cards": return await cards(...arguments[2]); … }
    /// throw new TypeError("no library operation " + arguments[1]);
    /// async function __claxModule1() { <its imports' bindings> <columns.js line 1>
    /// <columns.js lines 2…>
    /// return { __proto__: null, ["wipLimit"]: wipLimit };
    /// }
    /// }
    /// ```
    ///
    /// - Each call runs the function anew, so every module's top level is
    ///   fresh for every call, and its `clax` is the call's own parameter,
    ///   which no other call shares and every module of the call sees.
    /// - Every module other than `lib.js` is a function declared after
    ///   `lib.js`'s text, called once in the order the modules run
    ///   ([`Library::order`]) on `lib.js`'s first line, before any of its
    ///   code; what it returns is its exports, an object with no
    ///   prototype, which each module that imports it reads once, on its
    ///   own first line, into `const` bindings of the names it imports
    ///   (or one binding of the whole object, for `import * as`). So an
    ///   import is the value its module exported once its top level ran.
    /// - Each module's text is its own with its imports and its export
    ///   syntax blanked, lines kept, so line `N` of `lib.js` is line `N`
    ///   of the page module, and line `N` of another module is the page
    ///   module's line [`ModuleLines::line`]` + N - 1`.
    /// - A pack whose library is `lib.js` alone has just the first, the
    ///   call and the throw lines and the closing brace.
    /// - `arguments` cannot be bound in strict code, so the call line uses
    ///   no name the library could shadow but the exports' own; the
    ///   operation's name is compared, never looked up on an object, so no
    ///   inherited property answers one. No module declares a top-level
    ///   name that starts with `__clax` (section 5.4).
    #[must_use]
    pub fn page_module(&self) -> PageModule {
        let helpers: Vec<&String> = self.order.iter().filter(|p| *p != ENTRY).collect();
        let number: BTreeMap<&str, usize> = helpers
            .iter()
            .enumerate()
            .map(|(i, p)| (p.as_str(), i + 1))
            .collect();
        let bindings = |path: &str| -> String {
            let module = &self.modules[path];
            let mut out = String::new();
            for (import, to) in module.imports().iter().zip(self.imports_of(path)) {
                let Some(n) = number.get(to.as_str()) else {
                    continue;
                };
                match &import.bindings {
                    Bindings::None => {}
                    Bindings::Namespace(local) => {
                        out.push_str(&format!("const {local} = __claxM{n}; "));
                    }
                    Bindings::Named(names) => {
                        let fields: Vec<String> = names
                            .iter()
                            .map(|(imported, local)| format!("[{}]: {local}", json(imported)))
                            .collect();
                        out.push_str(&format!("const {{ {} }} = __claxM{n}; ", fields.join(", ")));
                    }
                }
            }
            out
        };
        let entry = &self.modules[ENTRY];
        let mut text = String::from(MODULE_PREFIX);
        for n in 1..=helpers.len() {
            text.push_str(&format!("const __claxM{n} = await __claxModule{n}(); "));
        }
        text.push_str(&bindings(ENTRY));
        text.push_str(entry.stripped());
        let mut call = String::from("switch (arguments[1]) {");
        for (name, e) in entry.exports() {
            // An export name is an operation's name; a JSON string literal
            // is a JavaScript one.
            call.push_str(&format!(
                " case {}: return await {}(...arguments[2]);",
                json(name),
                e.local
            ));
        }
        call.push_str(" }");
        text.push_str(&format!(
            "\n{call}\nthrow new TypeError(\"no library operation \" + arguments[1]);\n"
        ));
        let mut lines = vec![ModuleLines {
            path: ENTRY.to_string(),
            line: 1,
            lines: line_count(entry.stripped()),
        }];
        for path in &helpers {
            let n = number[path.as_str()];
            let module = &self.modules[path.as_str()];
            lines.push(ModuleLines {
                path: (*path).clone(),
                // `text` ends with a line feed: the next line is this one.
                line: 1 + text.bytes().filter(|&b| b == b'\n').count(),
                lines: line_count(module.stripped()),
            });
            text.push_str(&format!("async function __claxModule{n}() {{ "));
            text.push_str(&bindings(path));
            text.push_str(module.stripped());
            let mut object = String::from("{ __proto__: null");
            for (name, e) in module.exports() {
                object.push_str(&format!(", [{}]: {}", json(name), e.local));
            }
            object.push_str(" }");
            text.push_str(&format!("\nreturn {object};\n}}\n"));
        }
        text.push_str("}\n");
        PageModule {
            text,
            modules: lines,
        }
    }
}

/// `s` as a JSON string literal, which is a JavaScript one.
fn json(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The lines of `text`: its line feeds, and one more when its last line
/// has none.
fn line_count(text: &str) -> usize {
    let feeds = text.bytes().filter(|&b| b == b'\n').count();
    feeds + usize::from(!text.is_empty() && !text.ends_with('\n'))
}
