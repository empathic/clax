//! Reading the JSON files of a pack: the strict reader, and the steps
//! every object's check shares.

use crate::refusal::{Code, Fail, Place, Step};
use crate::version::{Member, Version, known};
use clax_surface::Pattern;
use clax_surface::json::{self, Node, quoted};
use std::collections::BTreeSet;

/// The JSON Pointer of the member `key` of the value at `parent`, whole:
/// `~` and `/` escaped as RFC 6901 escapes them, and a character that
/// would not show (a control character, one `clax_surface::hidden`
/// refuses) written as `\u{…}` so that a refusal stays one line. A
/// pointer is never cut short; a message cuts the values it quotes.
pub(crate) fn ptr(parent: &str, key: &str) -> String {
    let mut token = String::with_capacity(key.len());
    for c in key.chars() {
        match c {
            '~' => token.push_str("~0"),
            '/' => token.push_str("~1"),
            c if c.is_control() || clax_surface::hidden(c) => {
                token.push_str(&format!("\\u{{{:04x}}}", c as u32));
            }
            c => token.push(c),
        }
    }
    format!("{parent}/{token}")
}

/// The JSON Pointer of the item `i` of the array at `parent`.
pub(crate) fn idx(parent: &str, i: usize) -> String {
    format!("{parent}/{i}")
}

/// A refusal at the value `at`.
pub(crate) fn at(step: Step, code: Code, at: &str, message: impl Into<String>) -> Fail {
    Fail::new(step, code, Place::Pointer(at.to_string()), message)
}

/// The text of a JSON file of a pack as a tree, refused as `invalid_json`
/// at `step` with its line when it is not one JSON value with each key
/// of an object once, nested at most `nesting` deep.
pub(crate) fn read(text: &str, step: Step, nesting: usize) -> Result<Node, Fail> {
    // Every value takes a byte of the text at least: the text bounds
    // the values, which need no bound of their own.
    json::read(text, "file", nesting, text.len().saturating_add(1)).map_err(|e| {
        let line = e.line().unwrap_or(1);
        Fail::new(step, Code::InvalidJson, Place::Line(line), e.message)
    })
}

/// The members of the object at `at`.
pub(crate) fn object<'n>(
    node: &'n Node,
    at_: &str,
    step: Step,
    what: &str,
) -> Result<&'n [(String, Node)], Fail> {
    match node {
        Node::Obj(pairs) => Ok(pairs),
        other => Err(at(
            step,
            Code::InvalidField,
            at_,
            format!("{what} is an object, not {}", other.what()),
        )),
    }
}

/// The first member of `pairs` that `table` does not have in `version`,
/// and is not one of `skip`, as an `unknown_field` refusal at `step`.
pub(crate) fn unknown(
    pairs: &[(String, Node)],
    at_: &str,
    table: &[Member],
    skip: &[&str],
    version: Version,
    step: Step,
    what: &str,
) -> Result<(), Fail> {
    match pairs
        .iter()
        .find(|(k, _)| !known(table, k, version) && !skip.contains(&k.as_str()))
    {
        None => Ok(()),
        Some((k, _)) => {
            let names = table
                .iter()
                .filter(|m| m.since <= version)
                .map(|m| format!("`{}`", m.name))
                .collect::<Vec<_>>()
                .join(", ");
            Err(at(
                step,
                Code::UnknownField,
                &ptr(at_, k),
                format!(
                    "`{}` is not a member of {what} in Pack API {version}, which has {names}",
                    quoted(k)
                ),
            ))
        }
    }
}

/// The value of the member `key` of `pairs`, when it is given.
pub(crate) fn get<'n>(pairs: &'n [(String, Node)], key: &str) -> Option<&'n Node> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// The first of `required` that `pairs` lacks, as a `missing_field`
/// refusal at `step`, at the object.
pub(crate) fn missing(
    pairs: &[(String, Node)],
    at_: &str,
    required: &[&str],
    step: Step,
    what: &str,
) -> Result<(), Fail> {
    match required.iter().find(|k| get(pairs, k).is_none()) {
        None => Ok(()),
        Some(k) => Err(at(
            step,
            Code::MissingField,
            at_,
            format!("{what} has no `{k}`, which it needs"),
        )),
    }
}

/// A refusal of the value at `at` as being of the wrong type.
pub(crate) fn wrong(step: Step, at_: &str, node: &Node, expected: &str) -> Fail {
    let what = match node {
        Node::Null => "`null`, which is not leaving the member out: leave it out".to_string(),
        other => other.what().to_string(),
    };
    at(
        step,
        Code::InvalidField,
        at_,
        format!("this is {expected}, not {what}"),
    )
}

/// The string at `at`.
pub(crate) fn string<'n>(node: &'n Node, at_: &str, step: Step) -> Result<&'n str, Fail> {
    match node {
        Node::Str(s) => Ok(s),
        other => Err(wrong(step, at_, other, "a string")),
    }
}

/// The array at `at`.
pub(crate) fn array<'n>(node: &'n Node, at_: &str, step: Step) -> Result<&'n [Node], Fail> {
    match node {
        Node::Arr(items) => Ok(items),
        other => Err(wrong(step, at_, other, "an array")),
    }
}

/// The whole number at `at`, from `min` to `max`. A number written with
/// a fraction of zero (`1.0`) is a whole number, as JSON Schema's
/// `integer` has it.
pub(crate) fn whole(node: &Node, at_: &str, min: u64, max: u64, step: Step) -> Result<u64, Fail> {
    let expected = format!("a whole number from {min} to {max}");
    let Node::Num(n) = node else {
        return Err(wrong(step, at_, node, &expected));
    };
    let value = n.as_u64().or_else(|| {
        n.as_f64()
            .filter(|f| f.fract() == 0.0 && *f >= 0.0 && *f <= max as f64)
            .map(|f| f as u64)
    });
    match value {
        Some(v) if (min..=max).contains(&v) => Ok(v),
        _ => Err(at(
            step,
            Code::InvalidField,
            at_,
            format!("{n} is not {expected}"),
        )),
    }
}

/// An array of strings, each a [`Pattern`] given once: the types at
/// `type_step` (`invalid_field`), each pattern's grammar at `parse_step`
/// (`invalid_pattern`) and each given once at `dup_step`
/// (`duplicate_entry`), so that the first refusal is of the earliest
/// step over the whole array.
pub(crate) struct Patterns<'n> {
    items: Vec<(String, &'n str)>,
}

impl<'n> Patterns<'n> {
    pub fn types(node: &'n Node, at_: &str, step: Step) -> Result<Patterns<'n>, Fail> {
        let items = array(node, at_, step)?;
        let mut out = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            let here = idx(at_, i);
            let s = string(item, &here, step)?;
            out.push((here, s));
        }
        Ok(Patterns { items: out })
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn parse(&self, parse_step: Step, dup_step: Step) -> Result<Vec<Pattern>, Fail> {
        let mut out = Vec::with_capacity(self.items.len());
        for (here, s) in &self.items {
            out.push(Pattern::parse(s).map_err(|e| at(parse_step, Code::InvalidPattern, here, e))?);
        }
        duplicates(self.items.iter().map(|(h, s)| (h.as_str(), *s)), dup_step)?;
        Ok(out)
    }
}

/// The first string of `items` given a second time, as a
/// `duplicate_entry` refusal at the second.
pub(crate) fn duplicates<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    step: Step,
) -> Result<(), Fail> {
    let mut seen = BTreeSet::new();
    for (here, s) in items {
        if !seen.insert(s) {
            return Err(at(
                step,
                Code::DuplicateEntry,
                here,
                format!("`{}` is given twice: give each entry once", quoted(s)),
            ));
        }
    }
    Ok(())
}

/// Whether `s` is a dotted name of identifiers of ASCII letters, digits,
/// `_` and `$`: how `page` and `needs.packs` name an operation below its
/// surface. Its length is the surface's to bound: a name no operation of
/// the surface has is refused (`unknown_operation`).
pub(crate) fn dotted(s: &str) -> bool {
    s.split('.').all(|name| {
        let mut c = name.bytes();
        c.next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$')
            && c.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$')
    })
}
