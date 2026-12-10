//! `pack.json`, the manifest (Pack API reference, section 2).

use crate::collection::{CollectionPattern, PatternError};
use crate::doc::{
    self, array, at, dotted, duplicates, get, idx, missing, object, ptr, string, unknown, whole,
    wrong,
};
use crate::refusal::{Code, Fail, Step};
use crate::settings::Settings;
use crate::text::{NameOf, name_ok};
use crate::version::{self, Version, members};
use clax_surface::json::{Node, quoted};
use std::collections::{BTreeMap, BTreeSet};

/// The highest `data` a manifest may give: the largest signed 32-bit
/// whole number.
pub const MAX_DATA: u32 = i32::MAX.unsigned_abs();

/// How many libraries one chain of calls may pass through: a library the
/// script called and, below it, the packs it depends on (section 8.10),
/// three deep. A run's call journal places each level's inner calls in one
/// byte of an inner call's place (`clax_pack_run::inner_seq`), so a longer
/// chain has no place there; a pack whose `needs.packs` reach a longer one
/// is refused at publish (`dependency_too_deep`, step `C13`).
pub const PLACE_LEVELS: usize = 4;

/// A pack's manifest, read and checked.
///
/// [`read`] makes one from a `pack.json` that passes its own checks; the
/// checks that need the clax around it (the surface, the other packs,
/// `clax.json`) are [`crate::check`]'s.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Manifest {
    /// The version of the Pack API the pack is written against.
    pub version: Version,
    /// `needs.db.read`, in the order written.
    pub read: Vec<CollectionPattern>,
    /// `needs.db.write`, in the order written.
    pub write: Vec<CollectionPattern>,
    /// `needs.packs`: for each other pack of the clax this library may
    /// call, the names below its surface of the operations it may call,
    /// in the order written. Each operation is at
    /// `/needs/packs/<pack>/<index>`.
    pub packs: BTreeMap<String, Vec<String>>,
    /// The version of the shape of what the library stores; 0 when left
    /// out.
    pub data: u32,
    /// The names below the surface of the operations the open page
    /// answers beside those tagged `@waits`, in the order written: the
    /// entry `i` is at `/page/<i>`. Checked here as names; whether each
    /// names an operation is checked against the surface.
    pub page: Vec<String>,
}

/// Reads the text of `pack.json` and checks it, in the order of section
/// 2.4, up to `too_large` for too many patterns (step `C11`), and
/// `unknown_pack` (`C12`) against `listed`, the packs `clax.json` lists.
///
/// # Errors
/// The first refusal, in that order.
pub fn read(text: &str, settings: &Settings, listed: &BTreeSet<String>) -> Result<Manifest, Fail> {
    let node = doc::read(text, Step::C1, settings.json_nesting)?;
    let pairs = object(&node, "", Step::C2, "`pack.json`")?;
    missing(pairs, "", &["clax_pack"], Step::C3, "`pack.json`")?;
    let version = version_of(get(pairs, "clax_pack").unwrap_or(&Node::Null))?;
    version::supported(version)
        .map_err(|m| at(Step::C5, Code::UnsupportedVersion, "/clax_pack", m))?;

    // C6: every object's members, as far as each is an object.
    let what = "`pack.json`";
    unknown(pairs, "", members::PACK, &[], version, Step::C6, what)?;
    let needs = get(pairs, "needs");
    if let Some(Node::Obj(n)) = needs {
        unknown(
            n,
            "/needs",
            members::NEEDS,
            &[],
            version,
            Step::C6,
            "`needs`",
        )?;
        if let Some(Node::Obj(db)) = get(n, "db") {
            unknown(
                db,
                "/needs/db",
                members::NEEDS_DB,
                &[],
                version,
                Step::C6,
                "`needs.db`",
            )?;
        }
    }

    // C7: types, `null`, names and ranges.
    let data = match get(pairs, "data") {
        None => 0,
        Some(node) => u32::try_from(whole(node, "/data", 0, u64::from(MAX_DATA), Step::C7)?)
            .unwrap_or(MAX_DATA),
    };
    let page = match get(pairs, "page") {
        None => Vec::new(),
        Some(node) => names(node, "/page")?,
    };
    let (mut read, mut write) = (Vec::new(), Vec::new());
    let mut packs = BTreeMap::new();
    if let Some(node) = needs {
        let n = object(node, "/needs", Step::C7, "`needs`")
            .map_err(|_| wrong(Step::C7, "/needs", node, "an object"))?;
        if let Some(node) = get(n, "db") {
            let db = object(node, "/needs/db", Step::C7, "`needs.db`")
                .map_err(|_| wrong(Step::C7, "/needs/db", node, "an object"))?;
            for (key, list) in [("read", &mut read), ("write", &mut write)] {
                if let Some(node) = get(db, key) {
                    let here = format!("/needs/db/{key}");
                    for (i, item) in array(node, &here, Step::C7)?.iter().enumerate() {
                        list.push((idx(&here, i), string(item, &idx(&here, i), Step::C7)?));
                    }
                }
            }
        }
        if let Some(node) = get(n, "packs") {
            let p = object(node, "/needs/packs", Step::C7, "`needs.packs`")
                .map_err(|_| wrong(Step::C7, "/needs/packs", node, "an object"))?;
            for (name, ops) in p {
                let here = ptr("/needs/packs", name);
                if !name_ok(name, NameOf::Pack) {
                    return Err(at(
                        Step::C7,
                        Code::InvalidField,
                        &here,
                        crate::text::bad_name(name, NameOf::Pack),
                    ));
                }
                packs.insert(name.clone(), names(ops, &here)?);
            }
        }
    }

    // C8 and C9: each pattern's grammar, then its privacy, over both lists.
    let mut parsed = Vec::new();
    for (here, s) in read.iter().chain(&write) {
        parsed.push((here, CollectionPattern::parse(s)));
    }
    if let Some((here, Err(PatternError::Invalid(m)))) = parsed
        .iter()
        .find(|(_, r)| matches!(r, Err(PatternError::Invalid(_))))
    {
        return Err(at(Step::C8, Code::InvalidPath, here, m.clone()));
    }
    if let Some((here, Err(PatternError::Private(m)))) = parsed
        .iter()
        .find(|(_, r)| matches!(r, Err(PatternError::Private(_))))
    {
        return Err(at(Step::C9, Code::PrivatePath, here, m.clone()));
    }

    // C10: each entry once in its list.
    for list in [&read, &write] {
        duplicates(list.iter().map(|(h, s)| (h.as_str(), *s)), Step::C10)?;
    }
    let listed_at = |base: &str, list: &[String]| -> Vec<(String, String)> {
        list.iter()
            .enumerate()
            .map(|(i, s)| (idx(base, i), s.clone()))
            .collect()
    };
    let page_at = listed_at("/page", &page);
    duplicates(
        page_at.iter().map(|(h, s)| (h.as_str(), s.as_str())),
        Step::C10,
    )?;
    for (name, ops) in &packs {
        let ops_at = listed_at(&ptr("/needs/packs", name), ops);
        duplicates(
            ops_at.iter().map(|(h, s)| (h.as_str(), s.as_str())),
            Step::C10,
        )?;
    }

    // C11: how many patterns.
    for (key, list) in [("read", &read), ("write", &write)] {
        if list.len() > settings.patterns {
            return Err(at(
                Step::C11,
                Code::TooLarge,
                &format!("/needs/db/{key}"),
                format!(
                    "`needs.db.{key}` holds {} patterns, and the limit is {}",
                    list.len(),
                    settings.patterns
                ),
            ));
        }
    }

    // C12: each pack named is one the clax lists.
    if let Some(name) = packs.keys().find(|name| !listed.contains(*name)) {
        return Err(at(
            Step::C12,
            Code::UnknownPack,
            &ptr("/needs/packs", name),
            format!(
                "`{}` is not a pack of this clax: `clax.json`'s `bot.packs` does not list it",
                quoted(name)
            ),
        ));
    }

    let patterns = |list: &[(String, &str)]| {
        list.iter()
            .filter_map(|(_, s)| CollectionPattern::parse(s).ok())
            .collect()
    };
    Ok(Manifest {
        version,
        read: patterns(&read),
        write: patterns(&write),
        packs,
        data,
        page,
    })
}

/// The version `clax_pack` names (steps `C4`).
fn version_of(node: &Node) -> Result<Version, Fail> {
    let bad = |shown: String| {
        at(
            Step::C4,
            Code::InvalidVersion,
            "/clax_pack",
            format!(
                "{shown} is not a version of the Pack API: write major.minor, as a string (`\"1.0\"`)"
            ),
        )
    };
    match node {
        Node::Str(s) => Version::parse(s).ok_or_else(|| bad(format!("`{}`", quoted(s)))),
        other => Err(bad(other.what().to_string())),
    }
}

/// An array of names below a surface, each a dotted name of identifiers.
fn names(node: &Node, here: &str) -> Result<Vec<String>, Fail> {
    let items = array(node, here, Step::C7)?;
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let at_ = idx(here, i);
        let s = string(item, &at_, Step::C7)?;
        if !dotted(s) {
            return Err(at(
                Step::C7,
                Code::InvalidField,
                &at_,
                format!(
                    "`{}` is not an operation's name below its surface: identifiers of ASCII letters, digits, `_` and `$` joined by `.` (`columns.list`)",
                    quoted(s)
                ),
            ));
        }
        out.push(s.to_string());
    }
    Ok(out)
}
