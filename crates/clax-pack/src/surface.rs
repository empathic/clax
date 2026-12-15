//! A pack's surface (Pack API reference, section 4, and section 9, row
//! `D`): the operations its library answers, each with its parameters,
//! its result and the error codes it declares.

use crate::refusal::{Code, Fail, Place, Step};
use crate::settings::Settings;
use clax_surface::json::quoted;
use clax_surface::{Author, Definition, Limits, Operation, Reserved, Ty};
use std::collections::BTreeSet;

/// The name of `op` below its surface (`columns.list` for
/// `board.columns.list`).
#[must_use]
pub fn below<'d>(def: &Definition, op: &Operation<'d>) -> &'d str {
    op.name
        .strip_prefix(def.name())
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or(op.name)
}

/// The line of `text` that first holds `needle`, from 1.
fn line_of(text: &str, needle: &str) -> Option<usize> {
    text.lines().position(|l| l.contains(needle)).map(|i| i + 1)
}

/// Reads `surface.d.ts` of the pack `pack`, whose text keeps the text
/// rules: the pack's name is not reserved (step `D1`, checked on the
/// directory's name, before the text is read), the text reads as a
/// host's surface under `reserved`, declaring operations alone, none
/// tagged `@waits` (`D2`), its name is the directory's (`D3`), and no
/// operation's result holds a `Content` or an `Image`, which a library
/// cannot make (`D4`).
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
    if !def.kinds().is_empty() {
        return Err(Fail::new(
            Step::D2,
            Code::InvalidDefinition,
            line_of(text, "interface Kinds").map_or(Place::Whole, Place::Line),
            "`surface.d.ts` declares `interface Kinds`: a pack's surface declares operations and the interfaces they use, and no request kinds",
        ));
    }
    if let Some(op) = def.operations().find(|op| op.op.waits) {
        return Err(Fail::new(
            Step::D2,
            Code::InvalidDefinition,
            line_of(text, "@waits").map_or(Place::Whole, Place::Line),
            format!(
                "`{}` is tagged `@waits`: every operation of a pack is its library's, and a library never waits for a person",
                op.name
            ),
        ));
    }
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
    if let Some(op) = def
        .operations()
        .find(|op| holds_content(&def, &op.op.result))
    {
        return Err(Fail::new(
            Step::D4,
            Code::LibraryContent,
            Place::Whole,
            format!(
                "`{}`'s result holds a `Content` or an `Image`, which a library cannot make: return JSON values only",
                op.name
            ),
        ));
    }
    Ok(def)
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
