//! A pack's entries: skills, agents and cases (Pack API reference,
//! sections 4, 5 and 7).

use crate::doc::{
    self, Patterns, array, at, get, idx, missing, object, ptr, string, unknown, whole, wrong,
};
use crate::eval_case::{AgentKinds, EvalCase, read_eval, reserved_at};
use crate::refusal::{Code, Fail, Step};
use crate::settings::Settings;
use crate::surface::PackSurface;
use crate::text::{hidden_in, resolve};
use crate::version::{Member, Version, known, members};
use clax_core::db::{Level, MAX_PATH_BYTES, segment_ok};
use clax_surface::Pattern;
use clax_surface::json::{Node, quoted};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The files of one pack, by path from its directory.
pub type Files = BTreeMap<String, Vec<u8>>;

/// Text inline, or the file a reference names (section 1.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Text {
    Inline(String),
    File {
        /// The reference as written, from the entry's directory.
        reference: String,
        /// The file, from the pack's directory: `agents/groomer.txt`.
        path: String,
    },
}

impl Text {
    /// The text itself: inline, or the named file's, from `files`. A
    /// file that is not there, or not UTF-8, gives `None`; a checked
    /// pack has neither.
    #[must_use]
    pub fn resolve<'a>(&'a self, files: &'a Files) -> Option<&'a str> {
        match self {
            Text::Inline(s) => Some(s),
            Text::File { path, .. } => files.get(path).and_then(|b| std::str::from_utf8(b).ok()),
        }
    }
}

/// A skill file (section 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub description: String,
    pub about: Vec<Pattern>,
    pub text: Text,
}

/// An agent's own limits (section 5.1), each left out or from 1 to
/// `u32::MAX`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub max_steps: Option<u32>,
    pub max_run_credits: Option<u32>,
    pub max_run_minutes: Option<u32>,
}

/// An agent file (section 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub kind: String,
    pub allow: Vec<Pattern>,
    /// The model tier; `None` when left out, which is `"default"`.
    pub model: Option<String>,
    pub limits: Limits,
    pub words: Text,
    /// `start`: the lowest of a clax's db levels whose caller may start
    /// the agent; [`Level::Owner`] when left out, which only whoever
    /// answers for the clax (and their agents) meets.
    pub start: Level,
}

/// A seeded or expected store (section 7.2): collection path, then
/// document ID, then body.
pub type Store = BTreeMap<String, BTreeMap<String, Map<String, Value>>>;

/// What a case's call must end with.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// `expect.result`: the value the call must answer.
    Result(Value),
    /// `expect.error`: the code the call must fail with.
    Error(String),
}

/// What the store must hold after a case's call.
#[derive(Clone, Debug, PartialEq)]
pub enum Documents {
    /// Exactly the seed.
    Unchanged,
    /// This whole store.
    Store(Store),
}

/// A case file: a library test (section 7) or, from Pack API 1.1, an
/// eval (section 7.7).
#[derive(Clone, Debug, PartialEq)]
pub enum Case {
    Test(LibraryTest),
    Eval(EvalCase),
}

impl Case {
    /// The library test this case is, when it is one.
    #[must_use]
    pub fn test(&self) -> Option<&LibraryTest> {
        match self {
            Case::Test(t) => Some(t),
            Case::Eval(_) => None,
        }
    }

    /// The eval this case is, when it is one.
    #[must_use]
    pub fn eval(&self) -> Option<&EvalCase> {
        match self {
            Case::Eval(e) => Some(e),
            Case::Test(_) => None,
        }
    }
}

/// A library test: one call of one library operation on a scratch store
/// (section 7).
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryTest {
    /// The dotted name of the operation called: `board.move`.
    pub test: String,
    pub documents: Store,
    pub args: Vec<Value>,
    pub outcome: Outcome,
    /// `expect.documents`; `None` when the store is not checked.
    pub after: Option<Documents>,
}

/// The longest kind or model name: a name of a surface's
/// (`clax_surface::Limits::name_bytes`), as a kind is.
fn kind_bytes() -> usize {
    clax_surface::Limits::default().name_bytes
}

/// Whether `s` is an identifier of ASCII letters, digits, `_` and `$`.
fn identifier(s: &str) -> bool {
    let mut b = s.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_' || c == b'$')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
}

/// Whether `s` is a model tier's name: `^[a-z][a-z0-9_]*$`, at most 64
/// bytes.
pub(crate) fn tier(s: &str) -> bool {
    let mut b = s.bytes();
    s.len() <= kind_bytes()
        && b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Text written inline, or a reference to a file, as a skill's `text`
/// and an agent's `words` are: its type (`invalid_field` at `type_step`).
enum Written<'n> {
    Inline(&'n str),
    File(&'n str),
}

fn written<'n>(node: &'n Node, here: &str, step: Step) -> Result<Written<'n>, Fail> {
    match node {
        Node::Str(s) if s.is_empty() => Err(at(
            step,
            Code::InvalidField,
            here,
            "the text is empty: write it, or name its file with `{\"file\": …}`",
        )),
        Node::Str(s) => Ok(Written::Inline(s)),
        Node::Obj(pairs) => {
            let file = get(pairs, "file").unwrap_or(&Node::Null);
            Ok(Written::File(string(file, &ptr(here, "file"), step)?))
        }
        other => Err(wrong(
            step,
            here,
            other,
            "a string, or a file reference `{\"file\": …}`",
        )),
    }
}

/// Inline text that a model reads keeps what a file's text keeps: no
/// control character but tab and line feed (`invalid_field`), and no
/// hidden character (`hidden_character`, section 5.4), both at `step`.
fn readable(s: &str, here: &str, step: Step) -> Result<(), Fail> {
    if let Some(c) = s
        .chars()
        .find(|&c| c.is_control() && c != '\t' && c != '\n')
    {
        return Err(at(
            step,
            Code::InvalidField,
            here,
            format!(
                "the text holds the control character U+{:04X}: only tab and line feed are taken",
                c as u32
            ),
        ));
    }
    if let Some(c) = hidden_in(s) {
        return Err(at(
            step,
            Code::HiddenCharacter,
            here,
            format!(
                "the text holds U+{:04X}, {}",
                c as u32,
                crate::text::what_it_does(c)
            ),
        ));
    }
    Ok(())
}

/// The text `written` is, once its reference is checked (`invalid_reference`
/// at `ref_step`), names a file of the pack (`missing_reference` at
/// `missing_step`, and `invalid_field` there for an empty file), and its
/// inline text is within `limit` bytes (`too_large` at `size_step`). A
/// file's size is its own, held at step `B4`.
fn text_of(
    written: &Written<'_>,
    here: &str,
    dir: &str,
    files: &Files,
    limit: usize,
    (ref_step, missing_step, size_step): (Step, Step, Step),
) -> Result<Text, Fail> {
    match *written {
        Written::Inline(s) => {
            if s.len() > limit {
                return Err(at(
                    size_step,
                    Code::TooLarge,
                    here,
                    format!("the text is {} bytes, and the limit is {limit}", s.len()),
                ));
            }
            Ok(Text::Inline(s.to_string()))
        }
        Written::File(reference) => {
            let file_at = ptr(here, "file");
            let path = resolve(dir, reference)
                .map_err(|m| at(ref_step, Code::InvalidReference, &file_at, m))?;
            match files.get(&path) {
                None => Err(at(
                    missing_step,
                    Code::MissingReference,
                    &file_at,
                    format!("`{}` names no file of the pack", quoted(&path)),
                )),
                Some(bytes) if bytes.is_empty() => Err(at(
                    missing_step,
                    Code::InvalidField,
                    &file_at,
                    format!("`{}` is empty, and the text is not", quoted(&path)),
                )),
                Some(_) => Ok(Text::File {
                    reference: reference.to_string(),
                    path,
                }),
            }
        }
    }
}

/// Checks a member that names a file is an object of `file` alone.
fn reference_members(
    node: Option<&Node>,
    here: &str,
    version: Version,
    step: Step,
) -> Result<(), Fail> {
    if let Some(Node::Obj(pairs)) = node {
        unknown(
            pairs,
            here,
            members::REFERENCE,
            &[],
            version,
            step,
            "a file reference",
        )?;
    }
    Ok(())
}

fn reference_missing(node: Option<&Node>, here: &str, step: Step) -> Result<(), Fail> {
    if let Some(Node::Obj(pairs)) = node {
        missing(pairs, here, &["file"], step, "a file reference")?;
    }
    Ok(())
}

/// Reads a skill file's text and checks it, in the order of section 11's
/// rows `F1` to `F10`, against the pack's `files` and its surface.
///
/// # Errors
/// The first refusal, in that order.
pub fn read_skill(
    text: &str,
    version: Version,
    settings: &Settings,
    files: &Files,
    surface: &dyn PackSurface,
) -> Result<Skill, Fail> {
    let node = doc::read(text, Step::F1, settings.json_nesting)?;
    let pairs = object(&node, "", Step::F4, "a skill")?;
    unknown(pairs, "", members::SKILL, &[], version, Step::F2, "a skill")?;
    reference_members(get(pairs, "text"), "/text", version, Step::F2)?;
    missing(
        pairs,
        "",
        &["description", "about", "text"],
        Step::F3,
        "a skill",
    )?;
    reference_missing(get(pairs, "text"), "/text", Step::F3)?;

    let field = |k: &str| get(pairs, k).unwrap_or(&Node::Null);
    let description = string(field("description"), "/description", Step::F4)?;
    if description.is_empty()
        || description.contains(['\n', '\t'])
        || description.trim() != description
    {
        return Err(at(
            Step::F4,
            Code::InvalidField,
            "/description",
            "a skill's description is one line: not empty, no line feed or tab, no white space at either end",
        ));
    }
    let about = Patterns::types(field("about"), "/about", Step::F4)?;
    if about.is_empty() {
        return Err(at(
            Step::F4,
            Code::InvalidField,
            "/about",
            "`about` names at least one allow pattern of the pack's operations",
        ));
    }
    let written = written(field("text"), "/text", Step::F4)?;
    readable(description, "/description", Step::F4)?;
    if let Written::Inline(s) = written {
        readable(s, "/text", Step::F4)?;
    }

    let about_patterns = about.parse(Step::F5, Step::F6)?;
    for (i, p) in about_patterns.iter().enumerate() {
        if !surface.matches_any(p) {
            return Err(at(
                Step::F7,
                Code::PatternMatchesNothing,
                &idx("/about", i),
                format!(
                    "`{p}` matches no operation of the pack: a skill is about its own pack's operations"
                ),
            ));
        }
    }
    let text = text_of(
        &written,
        "/text",
        "skills",
        files,
        settings.text_bytes,
        (Step::F8, Step::F9, Step::F10),
    )?;
    if description.len() > settings.description_bytes {
        return Err(at(
            Step::F10,
            Code::TooLarge,
            "/description",
            format!(
                "the description is {} bytes, and the limit is {}",
                description.len(),
                settings.description_bytes
            ),
        ));
    }
    Ok(Skill {
        description: description.to_string(),
        about: about_patterns,
        text,
    })
}

/// Reads an agent's `limits` (step `G4` or `V3`).
pub(crate) fn limits(node: &Node, here: &str, step: Step) -> Result<Limits, Fail> {
    let pairs =
        object(node, here, step, "`limits`").map_err(|_| wrong(step, here, node, "an object"))?;
    let mut out = Limits::default();
    for (key, slot) in [
        ("max_steps", &mut out.max_steps),
        ("max_run_credits", &mut out.max_run_credits),
        ("max_run_minutes", &mut out.max_run_minutes),
    ] {
        if let Some(v) = get(pairs, key) {
            let n = whole(v, &ptr(here, key), 1, u64::from(u32::MAX), step)?;
            *slot = u32::try_from(n).ok();
        }
    }
    Ok(out)
}

/// Reads a start level (step `G4` or `V3`): one of the levels a db rule
/// names (`public`, `view`, `interact`, `admin`, `owner`).
pub(crate) fn start_level(node: &Node, here: &str, step: Step) -> Result<Level, Fail> {
    let s = string(node, here, step)?;
    Level::parse(s).ok_or_else(|| {
        at(
            step,
            Code::InvalidField,
            here,
            format!(
                "`{}` is not a level: `public`, `view`, `interact`, `admin` or `owner`, as a db rule names one",
                quoted(s)
            ),
        )
    })
}

/// Reads a model tier (step `G4` or `V3`).
pub(crate) fn model(node: &Node, here: &str, step: Step) -> Result<String, Fail> {
    let s = string(node, here, step)?;
    if !tier(s) {
        return Err(at(
            step,
            Code::InvalidField,
            here,
            format!(
                "`{}` is not a model tier's name: `^[a-z][a-z0-9_]*$`, at most 64 bytes (`quick`, `default`, `complex`)",
                quoted(s)
            ),
        ));
    }
    Ok(s.to_string())
}

/// Reads an agent file's text and checks it, in the order of section
/// 11's rows `G1` to `G11`, against the pack's `files` and its surface.
///
/// # Errors
/// The first refusal, in that order.
pub fn read_agent(
    text: &str,
    version: Version,
    settings: &Settings,
    files: &Files,
    surface: &dyn PackSurface,
) -> Result<Agent, Fail> {
    let node = doc::read(text, Step::G1, settings.json_nesting)?;
    let pairs = object(&node, "", Step::G4, "an agent")?;
    unknown(
        pairs,
        "",
        members::AGENT,
        &[],
        version,
        Step::G2,
        "an agent",
    )?;
    if let Some(Node::Obj(l)) = get(pairs, "limits") {
        unknown(
            l,
            "/limits",
            members::LIMITS,
            &[],
            version,
            Step::G2,
            "`limits`",
        )?;
    }
    reference_members(get(pairs, "words"), "/words", version, Step::G2)?;
    missing(pairs, "", &["kind", "allow", "words"], Step::G3, "an agent")?;
    reference_missing(get(pairs, "words"), "/words", Step::G3)?;

    let field = |k: &str| get(pairs, k).unwrap_or(&Node::Null);
    let kind = string(field("kind"), "/kind", Step::G4)?;
    if kind.len() > kind_bytes() || !identifier(kind) {
        return Err(at(
            Step::G4,
            Code::InvalidField,
            "/kind",
            format!(
                "`{}` is not a kind's name: an identifier of ASCII letters, digits, `_` and `$`, at most 64 bytes",
                quoted(kind)
            ),
        ));
    }
    let allow = Patterns::types(field("allow"), "/allow", Step::G4)?;
    let model = get(pairs, "model")
        .map(|m| model(m, "/model", Step::G4))
        .transpose()?;
    let agent_limits = get(pairs, "limits")
        .map(|l| limits(l, "/limits", Step::G4))
        .transpose()?
        .unwrap_or_default();
    let start = get(pairs, "start")
        .map(|s| start_level(s, "/start", Step::G4))
        .transpose()?
        .unwrap_or(Level::Owner);
    let written = written(field("words"), "/words", Step::G4)?;
    if let Written::Inline(s) = written {
        readable(s, "/words", Step::G4)?;
    }

    surface
        .kind(kind)
        .map_err(|m| at(Step::G5, Code::UnknownKind, "/kind", m))?;
    let allow = allow.parse(Step::G6, Step::G7)?;
    for (i, p) in allow.iter().enumerate() {
        if !surface.matches_any(p) {
            return Err(at(
                Step::G8,
                Code::PatternMatchesNothing,
                &idx("/allow", i),
                format!(
                    "`{p}` matches no operation of the pack: an agent uses its own pack's operations"
                ),
            ));
        }
    }
    let words = text_of(
        &written,
        "/words",
        "agents",
        files,
        settings.words_bytes,
        (Step::G9, Step::G10, Step::G11),
    )?;
    Ok(Agent {
        kind: kind.to_string(),
        allow,
        model,
        limits: agent_limits,
        words,
        start,
    })
}

/// Whether `s` is a case's `test`: `^[a-z][a-z0-9]*(\.<identifier>)+$`.
pub(crate) fn test_name(s: &str) -> bool {
    let mut parts = s.split('.');
    let surface = parts.next().unwrap_or("");
    let mut b = surface.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.contains('.')
        && parts.all(identifier)
}

/// Whether `s` is an error code as a case names one: `^[a-z][a-z0-9_]*$`.
pub(crate) fn error_code(s: &str) -> bool {
    let mut b = s.bytes();
    b.next().is_some_and(|c| c.is_ascii_lowercase())
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// A store's shape (at `step`, `H5` in a case): an object of objects.
pub(crate) fn store_shape<'n>(node: &'n Node, here: &str, step: Step) -> Result<Shape<'n>, Fail> {
    let collections = object(node, here, step, "a store")
        .map_err(|_| wrong(step, here, node, "an object of collections"))?;
    let mut out = Vec::with_capacity(collections.len());
    for (path, docs) in collections {
        let at_ = ptr(here, path);
        let docs_pairs = object(docs, &at_, step, "a collection")
            .map_err(|_| wrong(step, &at_, docs, "an object of documents by ID"))?;
        let docs = docs_pairs
            .iter()
            .map(|(id, body)| (ptr(&at_, id), id.as_str(), body))
            .collect();
        out.push((at_, path.as_str(), docs));
    }
    Ok(out)
}

/// Whether `path` is a collection path (section 3.1 without `*`).
pub(crate) fn collection_path(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    path.len() <= MAX_PATH_BYTES
        && !segs.len().is_multiple_of(2)
        && segs.iter().all(|s| segment_ok(s))
}

pub(crate) type Shape<'n> = Vec<(String, &'n str, Vec<(String, &'n str, &'n Node)>)>;

/// A store's paths (step `H8`).
pub(crate) fn store_paths(shape: &Shape<'_>) -> Result<(), Fail> {
    for (at_, path, docs) in shape {
        if !collection_path(path) {
            return Err(at(
                Step::H8,
                Code::InvalidPath,
                at_,
                format!(
                    "`{}` is not a collection path: an odd number of segments joined by `/`, each 1 to 200 bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`, at most 1,000 bytes",
                    quoted(path)
                ),
            ));
        }
        if let Some((at_, id, _)) = docs.iter().find(|(_, id, _)| !segment_ok(id)) {
            return Err(at(
                Step::H8,
                Code::InvalidPath,
                at_,
                format!(
                    "`{}` is not a document ID: 1 to 200 bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`",
                    quoted(id)
                ),
            ));
        }
    }
    Ok(())
}

/// A store's bodies (step `H9`): each a document the store takes, as
/// `clax_core::db::check_body` checks it before a write (a JSON object at
/// most 32 levels deep and 256 KiB as JSON, with no delete marker).
pub(crate) fn store_bodies(shape: &Shape<'_>) -> Result<Store, Fail> {
    let mut out = Store::new();
    for (_, path, docs) in shape {
        let collection = out.entry((*path).to_string()).or_default();
        for (at_, id, body) in docs {
            let v = body.to_value();
            if !v.is_object() {
                return Err(at(
                    Step::H9,
                    Code::InvalidDocument,
                    at_,
                    format!("a document's body is a JSON object, not {}", body.what()),
                ));
            }
            if let Err(e) = clax_core::db::check_body(&v, false) {
                return Err(at(
                    Step::H9,
                    Code::InvalidDocument,
                    at_,
                    format!("the store does not take this document: {e}"),
                ));
            }
            if let Value::Object(m) = v {
                collection.insert((*id).to_string(), m);
            }
        }
    }
    Ok(out)
}

/// Reads a case file's text and checks it, in the order of section 11's
/// rows `H1` to `H16`, against the pack's surface, and for an eval, its
/// agents (`agents`) and files (`files`, which a fixture's file is one
/// of). A document body is checked as the store checks one before a
/// write. A case is an eval when its pack names Pack API 1.1 or later and
/// the case has `eval` (section 7.7); else it is a library test, read as
/// 1.0 reads one, with what 1.1 adds for evals refused in a pack that
/// names 1.0 (`reserved_field`, section 7.5) and unknown to a library
/// test in a later one (`unknown_field`).
///
/// # Errors
/// The first refusal, in that order.
pub fn read_case(
    text: &str,
    version: Version,
    settings: &Settings,
    files: &Files,
    agents: &AgentKinds,
    surface: &dyn PackSurface,
) -> Result<Case, Fail> {
    let node = doc::read(text, Step::H1, settings.json_nesting)?;
    let pairs = object(&node, "", Step::H5, "a case")?;
    if version >= Version::V1_1 && get(pairs, "eval").is_some() {
        return read_eval(pairs, version, settings, files, agents, surface).map(Case::Eval);
    }
    read_test(pairs, version, surface).map(Case::Test)
}

/// Reads a library test whose object is `pairs` (rows `H2` to `H12`).
fn read_test(
    pairs: &[(String, Node)],
    version: Version,
    surface: &dyn PackSurface,
) -> Result<LibraryTest, Fail> {
    let expect = get(pairs, "expect");
    let expect_pairs = match expect {
        Some(Node::Obj(e)) => Some(e.as_slice()),
        _ => None,
    };

    // H2: members reserved for a later version: in 1.0 every member of
    // section 7.5; from 1.1, those no eval has.
    let case_reserved = reserved_at(version);
    let expect_reserved: Vec<&str> = members::EXPECT_RESERVED
        .iter()
        .copied()
        .filter(|k| !known(members::EVAL_EXPECT, k, version))
        .collect();
    let reserved = |pairs: &[(String, Node)], here: &str, names: &[&str], table: &[Member]| {
        match pairs
            .iter()
            .find(|(k, _)| names.contains(&k.as_str()) && !known(table, k, version))
        {
            None => Ok(()),
            Some((k, _)) if version < Version::V1_1 => Err(at(
                Step::H2,
                Code::ReservedField,
                &ptr(here, k),
                format!(
                    "`{k}` is reserved for evals and replays in a later minor version: Pack API {version} has library tests only"
                ),
            )),
            Some((k, _)) => Err(at(
                Step::H2,
                Code::ReservedField,
                &ptr(here, k),
                format!(
                    "`{k}` is reserved for replays in a later minor version: Pack API {version} has library tests and evals"
                ),
            )),
        }
    };
    reserved(pairs, "", &case_reserved, members::CASE)?;
    if let Some(e) = expect_pairs {
        reserved(e, "/expect", &expect_reserved, members::EXPECT)?;
        if version < Version::V1_1
            && let Some(Node::Arr(_)) = get(e, "documents")
        {
            return Err(at(
                Step::H2,
                Code::ReservedField,
                "/expect/documents",
                format!(
                    "an array of assertions as `expect.documents` is reserved for evals and replays in a later minor version: in Pack API {version} it is `\"unchanged\"` or the whole store"
                ),
            ));
        }
    }

    // H3, H4.
    unknown(
        pairs,
        "",
        members::CASE,
        &case_reserved,
        version,
        Step::H3,
        "a case",
    )?;
    if let Some(e) = expect_pairs {
        unknown(
            e,
            "/expect",
            members::EXPECT,
            &expect_reserved,
            version,
            Step::H3,
            "`expect`",
        )?;
    }
    missing(pairs, "", &["test", "expect"], Step::H4, "a case")?;
    if let Some(e) = expect_pairs
        && get(e, "result").is_none()
        && get(e, "error").is_none()
    {
        return Err(at(
            Step::H4,
            Code::MissingField,
            "/expect",
            "`expect` has neither `result` nor `error`: give the one the call must end with",
        ));
    }

    // H5: types, `null`, and both `result` and `error`.
    let field = |k: &str| get(pairs, k).unwrap_or(&Node::Null);
    let test = string(field("test"), "/test", Step::H5)?;
    if !test_name(test) {
        return Err(at(
            Step::H5,
            Code::InvalidField,
            "/test",
            format!(
                "`{}` is not an operation's dotted name: the pack's name, then the names below it, joined by `.` (`board.move`)",
                quoted(test)
            ),
        ));
    }
    let seed = get(pairs, "documents")
        .map(|d| store_shape(d, "/documents", Step::H5))
        .transpose()?;
    let args = match get(pairs, "args") {
        None => Vec::new(),
        Some(a) => array(a, "/args", Step::H5)?
            .iter()
            .map(Node::to_value)
            .collect(),
    };
    let e = object(field("expect"), "/expect", Step::H5, "`expect`")
        .map_err(|_| wrong(Step::H5, "/expect", field("expect"), "an object"))?;
    let outcome = match (get(e, "result"), get(e, "error")) {
        (Some(_), Some(_)) => {
            return Err(at(
                Step::H5,
                Code::InvalidField,
                "/expect",
                "`expect` gives both `result` and `error`: give the one the call must end with",
            ));
        }
        (Some(r), None) => Outcome::Result(r.to_value()),
        (None, Some(code)) => {
            let code = string(code, "/expect/error", Step::H5)?;
            if !error_code(code) {
                return Err(at(
                    Step::H5,
                    Code::InvalidField,
                    "/expect/error",
                    format!(
                        "`{}` is not an error code: lowercase letters, digits and `_`, starting with a letter",
                        quoted(code)
                    ),
                ));
            }
            Outcome::Error(code.to_string())
        }
        (None, None) => {
            return Err(at(
                Step::H4,
                Code::MissingField,
                "/expect",
                "`expect` has neither `result` nor `error`: give the one the call must end with",
            ));
        }
    };
    let after = match get(e, "documents") {
        None => None,
        Some(Node::Str(s)) if s == "unchanged" => Some(None),
        Some(d @ Node::Obj(_)) => Some(Some(store_shape(d, "/expect/documents", Step::H5)?)),
        Some(other) => {
            return Err(wrong(
                Step::H5,
                "/expect/documents",
                other,
                "`\"unchanged\"` or the whole store, an object",
            ));
        }
    };

    surface
        .library_operation(test)
        .map_err(|(code, m)| at(Step::H6, code, "/test", m))
        .map_err(|mut f| {
            if f.code == Code::NotLibraryOperation {
                f.step = Step::H7;
            }
            f
        })?;

    // H8, H9: the seed's and the expected store's paths, then bodies.
    for shape in seed.iter().chain(after.iter().flatten()) {
        store_paths(shape)?;
    }
    let documents = seed
        .as_ref()
        .map(store_bodies)
        .transpose()?
        .unwrap_or_default();
    let after = match after {
        None => None,
        Some(None) => Some(Documents::Unchanged),
        Some(Some(shape)) => Some(Documents::Store(store_bodies(&shape)?)),
    };
    let case = LibraryTest {
        test: test.to_string(),
        documents,
        args,
        outcome,
        after,
    };
    surface.case(&case)?;
    Ok(case)
}
