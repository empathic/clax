//! A pack's surface (Pack API reference, section 11, rows `D` and `E`),
//! who answers each of its operations (section 2.1), and what the
//! checks of its skills, agents and cases ask of it (rows `F` to `H`).

use crate::entries::{LibraryTest, Outcome};
use crate::eval_case::{AgentOf, EvalCase, PageReply};
use crate::refusal::{Code, Fail, Place, Step};
use crate::settings::Settings;
use clax_surface::json::quoted;
use clax_surface::{Author, Definition, Limits, Operation, Pattern, Reserved, Ty};
use std::collections::BTreeSet;

/// The codes a case may expect an operation to fail with beside its own
/// `@throws` codes (section 7.3): those a library call settles with
/// whatever the operation declares (section 8.8).
pub const PASSED_ON: &[&str] = &["conflict", "forbidden", "invalid_result", "provider_error"];

/// What the checks of a pack's skills, agents and cases ask of its
/// surface. Each method is the check of one step, made at that step, so
/// that within a file the first refusal is of the earliest step.
pub trait PackSurface {
    /// Whether `pattern` matches at least one operation of the pack's
    /// surface (steps `F7`, `G8`: `pattern_matches_nothing`).
    fn matches_any(&self, pattern: &Pattern) -> bool;

    /// Whether `kind` is a kind of the surface (step `G5`).
    ///
    /// # Errors
    /// The message of `unknown_kind`: the kind and the kinds there are.
    fn kind(&self, kind: &str) -> Result<(), String>;

    /// Whether `test`, a case's dotted name, names an operation of the
    /// pack that its library answers (steps `H6`, `H7`).
    ///
    /// # Errors
    /// `unknown_operation` or `not_library_operation`, and the message.
    fn library_operation(&self, test: &str) -> Result<(), (Code, String)>;

    /// The case's values against its operation (steps `H10` to `H12`):
    /// `args`, `expect.result`, `expect.error`.
    ///
    /// # Errors
    /// The refusal, at its step and pointer.
    fn case(&self, case: &LibraryTest) -> Result<(), Fail>;

    /// The pack's name, its surface's.
    fn pack(&self) -> &str;

    /// An eval's values against the surface (steps `H10`, `H11`, `H13`
    /// to `H15`): each page answer's `args` (which it gives back as
    /// `check_args` does) and `answer`, of a page operation; the agent
    /// (`agent`, as the pack's agents have it); the request, against the
    /// agent's kind; each page answer's operation, one the open page
    /// answers.
    ///
    /// # Errors
    /// The refusal, at its step and pointer.
    fn eval(&self, case: &mut EvalCase, agent: &AgentOf) -> Result<(), Fail>;
}

/// The name of `op` below its surface (`columns.list` for
/// `board.columns.list`).
#[must_use]
pub fn below<'a>(def: &Definition, op: &'a Operation<'_>) -> &'a str {
    op.name
        .strip_prefix(def.name())
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(op.name)
}

/// Reads `surface.d.ts` of the pack `pack`, whose text keeps the text
/// rules: the pack's name is not reserved (step `D1`, checked on the
/// directory's name, before the text is read), the text reads as a
/// host's surface under `reserved` (`D2`), and its name is the
/// directory's (`D3`).
///
/// # Errors
/// The first refusal, in that order.
pub fn read_surface(
    pack: &str,
    text: &str,
    reserved: &Reserved,
    settings: &Settings,
) -> Result<Definition, Fail> {
    if let Some(why) = reserved.refuses(pack) {
        return Err(Fail::new(
            Step::D1,
            Code::ReservedName,
            Place::Whole,
            format!("the pack `{pack}` may not take its name: {why}"),
        ));
    }
    let limits = Limits {
        file_bytes: settings.surface_bytes,
        ..Limits::default()
    };
    let def = clax_surface::parse(text, Author::Host { reserved }, &limits).map_err(|e| {
        Fail::new(
            Step::D2,
            Code::InvalidDefinition,
            e.line().map_or(Place::Whole, Place::Line),
            format!("`surface.d.ts` is not a host's surface: {}", e.message),
        )
    })?;
    if def.name() != pack {
        return Err(Fail::new(
            Step::D3,
            Code::NameMismatch,
            Place::Whole,
            format!(
                "the surface is named `{}`, and its pack's directory `{pack}`: a pack's surface takes its directory's name",
                quoted(def.name())
            ),
        ));
    }
    Ok(def)
}

/// Who answers each operation of a pack (section 2.1): the open page
/// those tagged `@waits` and those `page` lists, the library every
/// other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answerers {
    /// The names below the surface of the operations the page answers.
    pub page: BTreeSet<String>,
    /// The names below the surface of the operations the library
    /// answers, in the surface's declaration order.
    pub library: Vec<String>,
}

impl Answerers {
    /// The answerers of `def`'s operations, given `page`, the names a
    /// manifest's `page` lists, each an operation of `def` not tagged
    /// `@waits` (steps `E1` and `E2`).
    #[must_use]
    pub fn of(def: &Definition, page: &[String]) -> Answerers {
        let mut on_page = BTreeSet::new();
        let mut library = Vec::new();
        for op in def.operations() {
            let name = below(def, &op);
            if op.op.waits || page.iter().any(|p| p == name) {
                on_page.insert(name.to_string());
            } else {
                library.push(name.to_string());
            }
        }
        Answerers {
            page: on_page,
            library,
        }
    }

    /// Whether the library answers the operation named `op` below the
    /// surface.
    #[must_use]
    pub fn library_answers(&self, op: &str) -> bool {
        self.library.iter().any(|o| o == op)
    }
}

/// The refusals of a manifest's `page` against the surface (steps `E1`,
/// `E2`): the first of `E1` over the list, else the first of `E2`.
///
/// # Errors
/// The refusal, at its pointer.
pub(crate) fn check_page(def: &Definition, page: &[String]) -> Result<(), Fail> {
    for (i, name) in page.iter().enumerate() {
        if def.operation(&format!("{}.{name}", def.name())).is_none() {
            return Err(crate::doc::at(
                Step::E1,
                Code::UnknownOperation,
                &format!("/page/{i}"),
                format!(
                    "`page` names `{}`, which is no operation of the surface `{}`",
                    quoted(name),
                    def.name()
                ),
            ));
        }
    }
    for (i, name) in page.iter().enumerate() {
        if let Some(op) = def.operation(&format!("{}.{name}", def.name()))
            && op.op.waits
        {
            return Err(crate::doc::at(
                Step::E2,
                Code::PageListsWaits,
                &format!("/page/{i}"),
                format!(
                    "`page` lists `{}`, which is tagged `@waits`: the page answers every `@waits` operation without being told; leave it out",
                    quoted(name)
                ),
            ));
        }
    }
    Ok(())
}

/// The first library operation of `def` whose result holds a `Content`
/// or an `Image`, written there or in an interface it reaches (step
/// `E9`): a library makes none.
#[must_use]
pub(crate) fn content_result(def: &Definition, answerers: &Answerers) -> Option<String> {
    def.operations()
        .filter(|op| answerers.library_answers(below(def, op)))
        .find(|op| holds_content(def, &op.op.result))
        .map(|op| op.name.to_string())
}

/// Whether `ty` holds a `Content` or an `Image`, through the interfaces
/// it names, without recursing.
fn holds_content(def: &Definition, ty: &Ty) -> bool {
    let mut todo = vec![ty];
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    while let Some(t) = todo.pop() {
        match t {
            Ty::Content | Ty::Image => return true,
            Ty::Array(inner) | Ty::Record(inner) => todo.push(inner),
            Ty::Object(fields) => todo.extend(fields.iter().map(|f| &f.ty)),
            Ty::Union(alts) => todo.extend(alts.iter()),
            Ty::Named(name) => {
                if seen.insert(name.as_str())
                    && let Some(fields) = def.fields_of(name)
                {
                    todo.extend(fields.into_iter().map(|f| &f.ty));
                }
            }
            _ => {}
        }
    }
    false
}

/// A pack's surface and its answerers, as the checks of its skills,
/// agents and cases ask them.
pub(crate) struct Answers<'a> {
    pub def: &'a Definition,
    pub answerers: &'a Answerers,
}

impl PackSurface for Answers<'_> {
    fn matches_any(&self, pattern: &Pattern) -> bool {
        self.def.operations().any(|op| pattern.matches(op.name))
    }

    fn kind(&self, kind: &str) -> Result<(), String> {
        if self.def.kind(kind).is_some() {
            return Ok(());
        }
        let kinds: Vec<String> = self
            .def
            .kinds()
            .iter()
            .map(|k| format!("`{}`", k.name))
            .collect();
        Err(format!(
            "`{}` is not a kind of the surface `{}`, whose kinds are {}",
            quoted(kind),
            self.def.name(),
            if kinds.is_empty() {
                "none".to_string()
            } else {
                kinds.join(", ")
            }
        ))
    }

    fn library_operation(&self, test: &str) -> Result<(), (Code, String)> {
        let Some(op) = self.def.operation(test) else {
            return Err((
                Code::UnknownOperation,
                format!(
                    "`{}` is no operation of the pack: a case tests one of its library's operations, by its dotted name (`{}.…`)",
                    quoted(test),
                    self.def.name()
                ),
            ));
        };
        if !self.answerers.library_answers(below(self.def, &op)) {
            return Err((
                Code::NotLibraryOperation,
                format!(
                    "`{test}` is answered by the open page, not the library: a case tests a library operation"
                ),
            ));
        }
        Ok(())
    }

    fn case(&self, case: &LibraryTest) -> Result<(), Fail> {
        let Some(op) = self.def.operation(&case.test) else {
            return Ok(());
        };
        // The surface crate names an operation as a script calls it,
        // `clax.board.move`; a pack writes `board.move`.
        let unclaxed = |m: &str| m.strip_prefix("clax.").unwrap_or(m).to_string();
        op.check_args(&case.args).map_err(|e| {
            crate::doc::at(Step::H10, Code::InvalidArgs, "/args", unclaxed(&e.message))
        })?;
        match &case.outcome {
            // A library's result holds no `Content` (step `E9`), so what
            // the library returns is what the script receives: the
            // result's check, not the answer's.
            Outcome::Result(v) => op.check_result(v).map_err(|e| {
                crate::doc::at(
                    Step::H11,
                    Code::InvalidResult,
                    "/expect/result",
                    unclaxed(&e.message),
                )
            }),
            Outcome::Error(code) => {
                if op.op.throws.iter().any(|t| t == code) || PASSED_ON.contains(&code.as_str()) {
                    return Ok(());
                }
                let mut allowed: Vec<String> =
                    op.op.throws.iter().map(|t| format!("`{t}`")).collect();
                allowed.extend(PASSED_ON.iter().map(|t| format!("`{t}`")));
                Err(crate::doc::at(
                    Step::H12,
                    Code::UndeclaredError,
                    "/expect/error",
                    format!(
                        "`{code}` is not a code `{}` can fail with: it can fail with {}",
                        case.test,
                        allowed.join(", ")
                    ),
                ))
            }
        }
    }

    fn pack(&self) -> &str {
        self.def.name()
    }

    fn eval(&self, case: &mut EvalCase, agent: &AgentOf) -> Result<(), Fail> {
        let unclaxed = |m: &str| m.strip_prefix("clax.").unwrap_or(m).to_string();
        // The operation an answer names, when the open page answers it:
        // what H10 and H11 check against, and H15 refuses the others.
        let page_op = |name: &str| {
            self.def
                .operation(name)
                .filter(|op| self.answerers.page.contains(below(self.def, op)))
        };
        // H10: each answer's arguments, as a call's are checked and
        // given back, so that matching them is exact equality.
        for (i, answer) in case.page.iter_mut().enumerate() {
            let (Some(op), Some(args)) = (page_op(&answer.op), answer.args.as_ref()) else {
                continue;
            };
            let checked = op.check_args(args).map_err(|e| {
                crate::doc::at(
                    Step::H10,
                    Code::InvalidArgs,
                    &format!("/page/{i}/args"),
                    unclaxed(&e.message),
                )
            })?;
            answer.args = Some(checked);
        }
        // H11: each answer, as the page would send it (before Clax fills
        // in any `Content` it holds: a page is a provider).
        for (i, answer) in case.page.iter().enumerate() {
            let (Some(op), PageReply::Answer(v)) = (page_op(&answer.op), &answer.reply) else {
                continue;
            };
            op.check_answer(v).map_err(|e| {
                crate::doc::at(
                    Step::H11,
                    Code::InvalidResult,
                    &format!("/page/{i}/answer"),
                    unclaxed(&e.message),
                )
            })?;
        }
        // H13, H14: the agent, and the request against its kind.
        match agent {
            AgentOf::Unknown(why) => {
                return Err(crate::doc::at(
                    Step::H13,
                    Code::UnknownAgent,
                    "/eval",
                    why.clone(),
                ));
            }
            AgentOf::Unread => {}
            AgentOf::Kind(kind) => {
                if let Some(k) = self.def.kind(kind) {
                    k.check_request(self.def, &case.request).map_err(|e| {
                        crate::doc::at(Step::H14, Code::InvalidRequest, "/request", e.message)
                    })?;
                }
            }
        }
        // H15: each answer's operation is the open page's.
        for (i, answer) in case.page.iter().enumerate() {
            if page_op(&answer.op).is_some() {
                continue;
            }
            let why = if self.def.operation(&answer.op).is_some() {
                format!(
                    "`{}` is answered by the pack's library, not the open page: an eval scripts the page's answers only",
                    answer.op
                )
            } else {
                format!(
                    "`{}` is no operation of the pack: an eval scripts the answers of the open page's operations, by their dotted names (`{}.…`)",
                    quoted(&answer.op),
                    self.def.name()
                )
            };
            return Err(crate::doc::at(
                Step::H15,
                Code::NotPageOperation,
                &format!("/page/{i}/op"),
                why,
            ));
        }
        Ok(())
    }
}
