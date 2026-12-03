//! Variants: the documents of `clax:agents`, checked when written (Pack
//! API reference, sections 6.1 to 6.4, and 11.1).

use crate::doc::{Patterns, at, get, missing, object, string, unknown, wrong};
use crate::entries::{Limits, limits, model, start_level};
use crate::refusal::{Code, Fail, Place, Step};
use crate::settings::Settings;
use crate::text::{NameOf, bad_name, hidden_in, name_ok};
use crate::version::{Version, members};
use clax_core::db::Level;
use clax_surface::Pattern;
use clax_surface::json::{Node, quoted};

/// The collection that holds variants, and only variants.
pub const VARIANTS: &str = "clax:agents";

/// A variant, as written (section 6.2). Whether its base exists and
/// whether it narrows it are checked when a run starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// The pack of the base agent.
    pub pack: String,
    /// The base agent's name in its pack.
    pub agent: String,
    /// `None` when left out: the base's operations.
    pub allow: Option<Vec<Pattern>>,
    /// `None` when left out: the base's tier.
    pub model: Option<String>,
    /// Each left out is the base's.
    pub limits: Limits,
    /// The variant's own words; `None` when left out.
    pub words: Option<String>,
    /// `None` when left out: the base's start level. A variant may raise
    /// it and never lower it: checked when a run starts.
    pub start: Option<Level>,
}

/// Checks a write of the document `id` of `collection` whose body after
/// the write (an update's merged result, a `str_replace`'s replaced
/// text, read as JSON) is `body`, as section 6.4 says, in the order of
/// section 11.1: a collection below [`VARIANTS`] (`invalid_path`), the
/// document's ID, then the body. Every place is a JSON Pointer into the
/// body, or the whole document for the path and the ID.
///
/// The caller reads `body` itself: the store holds documents as JSON
/// values, so a key given twice in a document's text is the store's
/// reader's to refuse.
///
/// # Errors
/// The first refusal. A refused write stores nothing; its
/// invalid-argument message starts with the refusal as [`Fail`]'s
/// `Display` writes it, the code first.
///
/// Answers `Ok(None)` when `collection` is neither [`VARIANTS`] nor
/// below it: such a write is not a variant's.
pub fn check_write(
    collection: &str,
    id: &str,
    body: &serde_json::Value,
    settings: &Settings,
) -> Result<Option<Variant>, Fail> {
    if collection != VARIANTS {
        if collection.starts_with(&format!("{VARIANTS}/")) {
            return Err(Fail::new(
                Step::V1,
                Code::InvalidPath,
                Place::Whole,
                format!(
                    "`{}` is below `{VARIANTS}`, which holds variants only, with no collection below them",
                    quoted(collection)
                ),
            ));
        }
        return Ok(None);
    }
    if !name_ok(id, NameOf::Variant) {
        return Err(Fail::new(
            Step::V2,
            Code::InvalidName,
            Place::Whole,
            format!(
                "a variant's ID is its name: {}",
                bad_name(id, NameOf::Variant)
            ),
        ));
    }
    check(&node_of(body), settings).map(Some)
}

/// Whether `collection` is [`VARIANTS`] or below it: the writes
/// [`WriteCheck`] sees. A comparison of strings, nothing more.
#[must_use]
pub fn is_variants(collection: &str) -> bool {
    collection
        .strip_prefix(VARIANTS)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The check of section 6.4 as an artifact's store asks it of every
/// document write ([`clax_core::db::DocCheck`]): it covers [`VARIANTS`]
/// and the collections below it ([`is_variants`]) and no other, so a write
/// elsewhere costs one comparison of strings and reads nothing. A body is
/// [`check_write`]; a delete is never refused, here or below
/// [`VARIANTS`]. Whether the variant's base exists and
/// whether it narrows it are not checked here (section 6.4): a run's start
/// checks them against the base pack's hash in the current version (section 6.5).
#[derive(Clone, Debug, Default)]
pub struct WriteCheck {
    settings: Settings,
}

impl WriteCheck {
    /// The check under `settings` (a variant's words' limit).
    #[must_use]
    pub fn new(settings: Settings) -> WriteCheck {
        WriteCheck { settings }
    }
}

impl clax_core::db::DocCheck for WriteCheck {
    fn covers(&self, collection: &str) -> bool {
        is_variants(collection)
    }

    fn check(
        &self,
        collection: &str,
        id: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<(), String> {
        match body {
            Some(body) => check_write(collection, id, body, &self.settings)
                .map(|_| ())
                .map_err(|f| f.to_string()),
            // A delete is never refused: not for a variant's content, and
            // not below the collection, where only a document written
            // before writes were checked can be, and removing it is all
            // that can be done with it.
            None => Ok(()),
        }
    }
}

/// The value as a tree: the store's values hold each key once.
fn node_of(v: &serde_json::Value) -> Node {
    match v {
        serde_json::Value::Null => Node::Null,
        serde_json::Value::Bool(b) => Node::Bool(*b),
        serde_json::Value::Number(n) => Node::Num(n.clone()),
        serde_json::Value::String(s) => Node::Str(s.clone()),
        serde_json::Value::Array(a) => Node::Arr(a.iter().map(node_of).collect()),
        serde_json::Value::Object(m) => {
            Node::Obj(m.iter().map(|(k, v)| (k.clone(), node_of(v))).collect())
        }
    }
}

/// The body's own checks, steps `V3` to `V9`.
fn check(node: &Node, settings: &Settings) -> Result<Variant, Fail> {
    let version = Version::V1_0;
    let pairs = object(node, "", Step::V3, "a variant")?;

    // V3: types, `null`, and the form of `base`.
    let base = match get(pairs, "base") {
        None => None,
        Some(b) => Some(string(b, "/base", Step::V3)?),
    };
    let base = base
        .map(|b| {
            split_base(b).ok_or_else(|| {
                at(
                    Step::V3,
                    Code::InvalidField,
                    "/base",
                    format!(
                        "`{}` is not `<pack>/<agent>`: a pack's name, `/`, and an agent's name of that pack (`board/groomer`)",
                        quoted(b)
                    ),
                )
            })
        })
        .transpose()?;
    let allow = get(pairs, "allow")
        .map(|a| Patterns::types(a, "/allow", Step::V3))
        .transpose()?;
    let model = get(pairs, "model")
        .map(|m| model(m, "/model", Step::V3))
        .transpose()?;
    let variant_limits = get(pairs, "limits")
        .map(|l| limits(l, "/limits", Step::V3))
        .transpose()?
        .unwrap_or_default();
    let start = get(pairs, "start")
        .map(|s| start_level(s, "/start", Step::V3))
        .transpose()?;
    let words = match get(pairs, "words") {
        None => None,
        Some(Node::Str(s)) if !s.is_empty() => Some(s.as_str()),
        Some(Node::Str(_)) => {
            return Err(at(
                Step::V3,
                Code::InvalidField,
                "/words",
                "the words are empty: leave `words` out for none",
            ));
        }
        Some(other) => return Err(wrong(Step::V3, "/words", other, "a string, written inline")),
    };
    if let Some(c) = words.and_then(|w| {
        w.chars()
            .find(|&c| c.is_control() && c != '\t' && c != '\n')
    }) {
        return Err(at(
            Step::V3,
            Code::InvalidField,
            "/words",
            format!(
                "the words hold the control character U+{:04X}: only tab and line feed are taken",
                c as u32
            ),
        ));
    }

    missing(pairs, "", &["base"], Step::V4, "a variant")?;
    let (pack, agent) = base.unwrap_or_default();
    unknown(
        pairs,
        "",
        members::VARIANT,
        &[],
        version,
        Step::V5,
        "a variant",
    )?;
    if let Some(Node::Obj(l)) = get(pairs, "limits") {
        unknown(
            l,
            "/limits",
            members::LIMITS,
            &[],
            version,
            Step::V5,
            "`limits`",
        )?;
    }
    let allow = allow.map(|a| a.parse(Step::V6, Step::V7)).transpose()?;
    // V8: as many patterns as an allow list may hold, each no longer than
    // an operation's name can be: the bounds a kind's `@allow` and a
    // registration's `allow` are held to (`clax_surface::Limits::list`,
    // `name_bytes` and `depth`). At start each must also match an
    // operation its base holds (6.5).
    if let Some(allow) = &allow {
        let limits = clax_surface::Limits::default();
        if allow.len() > limits.list {
            return Err(at(
                Step::V8,
                Code::TooLarge,
                "/allow",
                format!(
                    "`allow` holds {} patterns, and the limit is {}",
                    allow.len(),
                    limits.list
                ),
            ));
        }
        let names = limits.depth.min(clax_surface::Limits::MAX_DEPTH) + 2;
        let longest = names * (limits.name_bytes + 1) + 2;
        if let Some(i) = allow.iter().position(|p| p.to_string().len() > longest) {
            return Err(at(
                Step::V8,
                Code::TooLarge,
                &format!("/allow/{i}"),
                format!(
                    "the pattern is longer than {longest} bytes, the longest an operation's name can be"
                ),
            ));
        }
    }
    if let Some(w) = words {
        if w.len() > settings.words_bytes {
            return Err(at(
                Step::V8,
                Code::TooLarge,
                "/words",
                format!(
                    "the words are {} bytes, and the limit is {}",
                    w.len(),
                    settings.words_bytes
                ),
            ));
        }
        if let Some(c) = hidden_in(w) {
            return Err(at(
                Step::V9,
                Code::HiddenCharacter,
                "/words",
                format!(
                    "the words hold U+{:04X}, {}",
                    c as u32,
                    crate::text::what_it_does(c)
                ),
            ));
        }
    }
    Ok(Variant {
        pack: pack.to_string(),
        agent: agent.to_string(),
        allow,
        model,
        limits: variant_limits,
        words: words.map(str::to_string),
        start,
    })
}

/// `<pack>/<agent>`, when `base` is one.
fn split_base(base: &str) -> Option<(&str, &str)> {
    let (pack, agent) = base.split_once('/')?;
    (name_ok(pack, NameOf::Pack) && name_ok(agent, NameOf::Agent)).then_some((pack, agent))
}
