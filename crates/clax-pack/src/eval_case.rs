//! An eval (Pack API reference, section 7.7; Pack API 1.1): one of the
//! pack's agents, run by a model on fixture documents, and what must hold
//! when the run ends. How a trial of one is judged is [`crate::eval`]'s.

use crate::doc::{
    self, Patterns, array, at, get, idx, missing, object, ptr, string, unknown, whole, wrong,
};
use crate::entries::{
    Files, Store, collection_path, error_code, store_bodies, store_paths, store_shape, test_name,
};
use crate::refusal::{Code, Fail, Step};
use crate::settings::Settings;
use crate::surface::PackSurface;
use crate::text::{NameOf, PATH_SEGMENTS, name_ok, segment_ok};
use crate::version::{Version, known, members};
use clax_surface::Pattern;
use clax_surface::json::{Node, quoted};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The directory below `cases/` that holds the files an eval's `fixture`
/// names.
pub const FIXTURES_DIR: &str = "fixtures";

/// What a page call an eval scripts is answered with.
#[derive(Clone, Debug, PartialEq)]
pub enum PageReply {
    /// `answer`: the value the page answers, as a page sends it
    /// (`Operation::check_answer`).
    Answer(Value),
    /// `error`: the code the call fails with.
    Error(String),
}

/// One answer of the open page that an eval scripts (`page`).
#[derive(Clone, Debug, PartialEq)]
pub struct PageAnswer {
    /// The operation's dotted name: `board.selection`.
    pub op: String,
    /// The arguments of the call it answers, as `Operation::check_args`
    /// gives them back (one per parameter, `null` for one left out), so
    /// that a call's arguments are compared with them by exact equality;
    /// `None` answers the calls of `op` in order among the entries of
    /// `op` with no `args`.
    pub args: Option<Vec<Value>>,
    pub reply: PageReply,
}

/// What a run's result must be (`expect.result`): matched, not compared.
#[derive(Clone, Debug, PartialEq)]
pub enum Matcher {
    /// Exactly this value (section 7.4's equality): `{"equals": v}`, or
    /// any value that is not an object.
    Equals(Value),
    /// A number, or an array's length, at least `min` and at most `max`
    /// (compared as IEEE 754 doubles, as section 7.4 compares numbers):
    /// `{"min": n}`, `{"max": n}` or both, and nothing else, each as the
    /// case writes it.
    Bound {
        min: Option<serde_json::Number>,
        max: Option<serde_json::Number>,
    },
    /// An object whose members named here each match; members not named
    /// are not checked.
    Members(BTreeMap<String, Matcher>),
}

/// An assertion over the documents after a run (`expect.documents`):
/// the documents of `collection` whose top-level fields equal those of
/// `filter`, each by section 7.4's equality, as `db.query`'s field
/// equality selects them, are `count` in number.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentCount {
    pub collection: String,
    /// `where`; empty for every document of the collection.
    pub filter: Map<String, Value>,
    pub count: u64,
}

/// What must hold when an eval's run ends (`expect`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EvalExpect {
    /// `expect.result`: the run finishes, with a result this matches.
    pub result: Option<Matcher>,
    /// `expect.documents`: each holds of the store after the run.
    pub documents: Vec<DocumentCount>,
    /// `expect.calls.never`: no call of the run matches one.
    pub never: Vec<Pattern>,
    /// `expect.calls.always`: each matches at least one call of the run.
    pub always: Vec<Pattern>,
    /// `expect.cost.steps.max`: the run commits at most this many steps.
    pub max_steps: Option<u32>,
}

/// An eval (section 7.7).
#[derive(Clone, Debug, PartialEq)]
pub struct EvalCase {
    /// The agent run, as the case names it: `<pack>/<agent>`, an agent of
    /// this pack.
    pub agent: String,
    /// The request the run is started with, a value of the agent's
    /// kind's request type.
    pub request: Value,
    /// The documents the run's scratch store is seeded with (section
    /// 7.2), each at version 1.
    pub fixture: Store,
    /// The file `fixture` was read from, from the pack's directory
    /// (`cases/fixtures/backlog.json`); `None` for a fixture written in
    /// the case, or none.
    pub fixture_file: Option<String>,
    /// How the open page answers the run's calls of its operations.
    pub page: Vec<PageAnswer>,
    pub expect: EvalExpect,
    /// Runs at each tier.
    pub trials: u32,
    /// Of `trials`, how many must pass for the case to pass at a tier.
    pub pass: u32,
    /// The model tiers the case runs at, in order, each once.
    pub tiers: Vec<String>,
}

/// What a pack's check knows of an agent an eval names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentOf {
    /// An agent of the pack read without a refusal, of this kind.
    Kind(String),
    /// An agent file of the pack that was refused: its kind is not known,
    /// and the request is not checked.
    Unread,
    /// No agent of the pack: the message of `unknown_agent`.
    Unknown(String),
}

/// The agents of a pack as an eval's check reads them: each agent file's
/// name, with its kind when the file was read without a refusal.
pub type AgentKinds = BTreeMap<String, Option<String>>;

/// The members of a case that the reading of an eval at `version` refuses
/// `reserved_field` (step `H2`): those of section 7.5 that no table of
/// `version` names.
pub(crate) fn reserved_at(version: Version) -> Vec<&'static str> {
    members::CASE_RESERVED
        .iter()
        .copied()
        .filter(|k| !known(members::EVAL, k, version) && !known(members::CASE, k, version))
        .collect()
}

/// Reads `expect.result` as a matcher (step `H5`).
fn matcher(node: &Node, here: &str) -> Result<Matcher, Fail> {
    let Node::Obj(pairs) = node else {
        return Ok(Matcher::Equals(node.to_value()));
    };
    if let Some(v) = get(pairs, "equals") {
        if pairs.len() != 1 {
            return Err(at(
                Step::H5,
                Code::InvalidField,
                here,
                "a matcher with `equals` has no other member: `{\"equals\": v}` is exactly `v`",
            ));
        }
        return Ok(Matcher::Equals(v.to_value()));
    }
    let bound = !pairs.is_empty() && pairs.iter().all(|(k, _)| k == "min" || k == "max");
    if bound {
        let mut b: (Option<serde_json::Number>, Option<serde_json::Number>) = (None, None);
        for (k, v) in pairs {
            let n = match v {
                Node::Num(n) => Some(n.clone()),
                _ => None,
            };
            let Some(n) = n else {
                return Err(wrong(
                    Step::H5,
                    &ptr(here, k),
                    v,
                    "a number: an object of `min` and `max` bounds a number or an array's length (write `{\"equals\": …}` for an object holding them)",
                ));
            };
            if k == "min" {
                b.0 = Some(n);
            } else {
                b.1 = Some(n);
            }
        }
        if let (Some(lo), Some(hi)) = (&b.0, &b.1)
            && lo.as_f64() > hi.as_f64()
        {
            return Err(at(
                Step::H5,
                Code::InvalidField,
                here,
                format!("`min` {lo} is above `max` {hi}: no value is within them"),
            ));
        }
        return Ok(Matcher::Bound { min: b.0, max: b.1 });
    }
    let mut out = BTreeMap::new();
    for (k, v) in pairs {
        out.insert(k.clone(), matcher(v, &ptr(here, k))?);
    }
    Ok(Matcher::Members(out))
}

/// Whether `node` is a reference to a fixture's file (`{"file": "…"}`):
/// an object whose `file` is a string, which no store is (a store's
/// collections are objects).
fn is_reference(node: &Node) -> bool {
    matches!(node.get("file"), Some(Node::Str(_)))
}

/// The file a fixture's reference names, from the pack's directory: the
/// reference is relative to `cases/`, below `cases/fixtures/`, and ends in
/// `.json`.
///
/// # Errors
/// Why the reference breaks those rules or section 1.2's path rules.
pub fn fixture_path(reference: &str) -> Result<String, String> {
    let rules = "a fixture's file is a path relative to `cases/`, below `fixtures/`, ending in `.json`: segments of ASCII letters, digits, `_`, `-` and `.` joined by `/`, none starting with `.`, each at most 64 bytes";
    let bad = |why: &str| {
        Err(format!(
            "`{}` is not a fixture's file: {why}; {rules}",
            quoted(reference)
        ))
    };
    if reference.starts_with('/') {
        return bad("it starts with `/`");
    }
    let segs: Vec<&str> = reference.split('/').collect();
    if !segs.iter().all(|s| segment_ok(s)) {
        return bad("a segment breaks the path rules");
    }
    if segs.len() < 2 || segs[0] != FIXTURES_DIR {
        return bad("it is not below `fixtures/`");
    }
    if !reference.ends_with(".json") {
        return bad("it does not end in `.json`");
    }
    if segs.len() + 1 > PATH_SEGMENTS {
        return bad("it is more than 8 segments deep in the pack");
    }
    Ok(format!("cases/{reference}"))
}

/// Reads an eval whose object is `pairs` and checks it, in the order of
/// section 11's rows `H2` to `H16`: against the pack's surface, its
/// agents (`agents`) and its files (`files`, for a fixture's file).
///
/// # Errors
/// The first refusal, in that order.
pub(crate) fn read_eval(
    pairs: &[(String, Node)],
    version: Version,
    settings: &Settings,
    files: &Files,
    agents: &AgentKinds,
    surface: &dyn PackSurface,
) -> Result<EvalCase, Fail> {
    // H2: members reserved for a later version.
    let reserved = reserved_at(version);
    if let Some((k, _)) = pairs.iter().find(|(k, _)| reserved.contains(&k.as_str())) {
        return Err(at(
            Step::H2,
            Code::ReservedField,
            &ptr("", k),
            format!(
                "`{k}` is reserved for replays in a later minor version: Pack API {version} has library tests and evals"
            ),
        ));
    }

    // H3: members no table of the eval names, at every depth.
    unknown(
        pairs,
        "",
        members::EVAL,
        &reserved,
        version,
        Step::H3,
        "an eval",
    )?;
    let field = |k: &str| get(pairs, k);
    if let Some(Node::Obj(e)) = field("expect") {
        unknown(
            e,
            "/expect",
            members::EVAL_EXPECT,
            &[],
            version,
            Step::H3,
            "an eval's `expect`",
        )?;
        if let Some(Node::Obj(c)) = get(e, "calls") {
            unknown(
                c,
                "/expect/calls",
                members::EVAL_CALLS,
                &[],
                version,
                Step::H3,
                "`expect.calls`",
            )?;
        }
        if let Some(Node::Obj(c)) = get(e, "cost") {
            unknown(
                c,
                "/expect/cost",
                members::EVAL_COST,
                &[],
                version,
                Step::H3,
                "`expect.cost`",
            )?;
            if let Some(Node::Obj(s)) = get(c, "steps") {
                unknown(
                    s,
                    "/expect/cost/steps",
                    members::EVAL_STEPS,
                    &[],
                    version,
                    Step::H3,
                    "`expect.cost.steps`",
                )?;
            }
        }
        if let Some(Node::Arr(items)) = get(e, "documents") {
            for (i, item) in items.iter().enumerate() {
                if let Node::Obj(d) = item {
                    let here = idx("/expect/documents", i);
                    unknown(
                        d,
                        &here,
                        members::EVAL_COUNT,
                        &[],
                        version,
                        Step::H3,
                        "an assertion of `expect.documents`",
                    )?;
                }
            }
        }
    }
    if let Some(Node::Arr(items)) = field("page") {
        for (i, item) in items.iter().enumerate() {
            if let Node::Obj(p) = item {
                unknown(
                    p,
                    &idx("/page", i),
                    members::PAGE_ANSWER,
                    &[],
                    version,
                    Step::H3,
                    "a page answer",
                )?;
            }
        }
    }
    if let Some(f @ Node::Obj(r)) = field("fixture")
        && is_reference(f)
    {
        unknown(
            r,
            "/fixture",
            members::REFERENCE,
            &[],
            version,
            Step::H3,
            "a file reference",
        )?;
    }

    // H4: what is required.
    missing(
        pairs,
        "",
        &["eval", "request", "expect"],
        Step::H4,
        "an eval",
    )?;
    if let Some(Node::Arr(items)) = field("page") {
        for (i, item) in items.iter().enumerate() {
            if let Node::Obj(p) = item {
                let here = idx("/page", i);
                missing(p, &here, &["op"], Step::H4, "a page answer")?;
                if get(p, "answer").is_none() && get(p, "error").is_none() {
                    return Err(at(
                        Step::H4,
                        Code::MissingField,
                        &here,
                        "a page answer has neither `answer` nor `error`: give the one the call ends with",
                    ));
                }
            }
        }
    }
    if let Some(Node::Obj(e)) = field("expect")
        && let Some(Node::Arr(items)) = get(e, "documents")
    {
        for (i, item) in items.iter().enumerate() {
            if let Node::Obj(d) = item {
                missing(
                    d,
                    &idx("/expect/documents", i),
                    &["collection", "count"],
                    Step::H4,
                    "an assertion of `expect.documents`",
                )?;
            }
        }
    }

    // H5: types, `null`, and each member's own rules.
    let req = |k: &str| field(k).unwrap_or(&Node::Null);
    let agent = string(req("eval"), "/eval", Step::H5)?;
    let named = agent
        .split_once('/')
        .filter(|(p, a)| name_ok(p, NameOf::Pack) && name_ok(a, NameOf::Agent));
    let Some((agent_pack, agent_name)) = named else {
        return Err(at(
            Step::H5,
            Code::InvalidField,
            "/eval",
            format!(
                "`{}` is not an agent's name: its pack's name, `/`, then the agent's (`board/groomer`)",
                quoted(agent)
            ),
        ));
    };
    let request = match req("request") {
        Node::Null => {
            return Err(wrong(
                Step::H5,
                "/request",
                &Node::Null,
                "the request, a value",
            ));
        }
        r => r.to_value(),
    };
    enum Fixture<'n> {
        File(&'n str),
        Inline(crate::entries::Shape<'n>),
    }
    let fixture = match field("fixture") {
        None => None,
        Some(f) if is_reference(f) => match f.get("file") {
            Some(Node::Str(s)) => Some(Fixture::File(s)),
            _ => None,
        },
        Some(f) => Some(Fixture::Inline(store_shape(f, "/fixture", Step::H5)?)),
    };
    let mut page = Vec::new();
    if let Some(p) = field("page") {
        for (i, item) in array(p, "/page", Step::H5)?.iter().enumerate() {
            let here = idx("/page", i);
            let entry = object(item, &here, Step::H5, "a page answer")
                .map_err(|_| wrong(Step::H5, &here, item, "a page answer, an object"))?;
            let op = string(
                get(entry, "op").unwrap_or(&Node::Null),
                &ptr(&here, "op"),
                Step::H5,
            )?;
            if !test_name(op) {
                return Err(at(
                    Step::H5,
                    Code::InvalidField,
                    &ptr(&here, "op"),
                    format!(
                        "`{}` is not an operation's dotted name: the pack's name, then the names below it, joined by `.` (`board.selection`)",
                        quoted(op)
                    ),
                ));
            }
            let args = get(entry, "args")
                .map(|a| {
                    array(a, &ptr(&here, "args"), Step::H5)
                        .map(|a| a.iter().map(Node::to_value).collect())
                })
                .transpose()?;
            let reply = match (get(entry, "answer"), get(entry, "error")) {
                (Some(_), Some(_)) => {
                    return Err(at(
                        Step::H5,
                        Code::InvalidField,
                        &here,
                        "a page answer gives both `answer` and `error`: give the one the call ends with",
                    ));
                }
                (Some(a), None) => PageReply::Answer(a.to_value()),
                (None, Some(code)) => {
                    let at_ = ptr(&here, "error");
                    let code = string(code, &at_, Step::H5)?;
                    if !error_code(code) {
                        return Err(at(
                            Step::H5,
                            Code::InvalidField,
                            &at_,
                            format!(
                                "`{}` is not an error code: lowercase letters, digits and `_`, starting with a letter",
                                quoted(code)
                            ),
                        ));
                    }
                    PageReply::Error(code.to_string())
                }
                (None, None) => unreachable!("refused at H4"),
            };
            page.push(PageAnswer {
                op: op.to_string(),
                args,
                reply,
            });
        }
    }
    let e = object(req("expect"), "/expect", Step::H5, "`expect`")
        .map_err(|_| wrong(Step::H5, "/expect", req("expect"), "an object"))?;
    let mut expect = EvalExpect::default();
    if let Some(r) = get(e, "result") {
        expect.result = Some(matcher(r, "/expect/result")?);
    }
    let mut counts = Vec::new();
    if let Some(d) = get(e, "documents") {
        for (i, item) in array(d, "/expect/documents", Step::H5)
            .map_err(|_| {
                wrong(
                    Step::H5,
                    "/expect/documents",
                    d,
                    "an array of assertions `{collection, where?, count}`",
                )
            })?
            .iter()
            .enumerate()
        {
            let here = idx("/expect/documents", i);
            let a = object(item, &here, Step::H5, "an assertion")
                .map_err(|_| wrong(Step::H5, &here, item, "an assertion, an object"))?;
            let collection = string(
                get(a, "collection").unwrap_or(&Node::Null),
                &ptr(&here, "collection"),
                Step::H5,
            )?;
            let filter = match get(a, "where") {
                None => Map::new(),
                Some(w @ Node::Obj(_)) => match w.to_value() {
                    Value::Object(m) => m,
                    _ => Map::new(),
                },
                Some(other) => {
                    return Err(wrong(
                        Step::H5,
                        &ptr(&here, "where"),
                        other,
                        "an object of fields",
                    ));
                }
            };
            // A count is a number of documents: a whole number as an
            // agent's limits are (section 5.1).
            let count = whole(
                get(a, "count").unwrap_or(&Node::Null),
                &ptr(&here, "count"),
                0,
                u64::from(u32::MAX),
                Step::H5,
            )?;
            counts.push((here, collection, filter, count));
        }
    }
    let mut calls = (None, None);
    if let Some(c) = get(e, "calls") {
        let c = object(c, "/expect/calls", Step::H5, "`expect.calls`")
            .map_err(|_| wrong(Step::H5, "/expect/calls", c, "an object"))?;
        if let Some(n) = get(c, "never") {
            calls.0 = Some(Patterns::types(n, "/expect/calls/never", Step::H5)?);
        }
        if let Some(a) = get(c, "always") {
            calls.1 = Some(Patterns::types(a, "/expect/calls/always", Step::H5)?);
        }
    }
    if let Some(c) = get(e, "cost") {
        let c = object(c, "/expect/cost", Step::H5, "`expect.cost`")
            .map_err(|_| wrong(Step::H5, "/expect/cost", c, "an object"))?;
        if let Some(s) = get(c, "steps") {
            let s = object(s, "/expect/cost/steps", Step::H5, "`expect.cost.steps`")
                .map_err(|_| wrong(Step::H5, "/expect/cost/steps", s, "an object"))?;
            if let Some(m) = get(s, "max") {
                // As an agent's own `max_steps` (section 5.1).
                let n = whole(
                    m,
                    "/expect/cost/steps/max",
                    1,
                    u64::from(u32::MAX),
                    Step::H5,
                )?;
                expect.max_steps = u32::try_from(n).ok();
            }
        }
    }
    // Trials and passes are counts of runs: whole numbers as an agent's
    // limits are (section 5.1).
    let trials = match field("trials") {
        None => 1,
        Some(t) => whole(t, "/trials", 1, u64::from(u32::MAX), Step::H5)?,
    };
    let pass = match field("pass") {
        None => trials,
        Some(p) => whole(p, "/pass", 1, u64::from(u32::MAX), Step::H5)?,
    };
    if pass > trials {
        return Err(at(
            Step::H5,
            Code::InvalidField,
            "/pass",
            format!("`pass` is {pass}, more than the {trials} trials: at most `trials` can pass"),
        ));
    }
    let mut tiers = Vec::new();
    match field("tiers") {
        None => tiers.push("default".to_string()),
        Some(t) => {
            let items = array(t, "/tiers", Step::H5)?;
            if items.is_empty() {
                return Err(at(
                    Step::H5,
                    Code::InvalidField,
                    "/tiers",
                    "`tiers` names at least one model tier: leave it out for `[\"default\"]`",
                ));
            }
            let mut seen = BTreeSet::new();
            for (i, item) in items.iter().enumerate() {
                let here = idx("/tiers", i);
                let s = crate::entries::model(item, &here, Step::H5)?;
                if !seen.insert(s.clone()) {
                    return Err(at(
                        Step::H5,
                        Code::DuplicateEntry,
                        &here,
                        format!("`{}` is given twice: give each tier once", quoted(&s)),
                    ));
                }
                tiers.push(s);
            }
        }
    }
    if let Some(p) = &calls.0 {
        expect.never = p.parse(Step::H5, Step::H5)?;
    }
    if let Some(p) = &calls.1 {
        expect.always = p.parse(Step::H5, Step::H5)?;
    }

    // H8, H9: an inline fixture's paths and bodies, and each assertion's
    // collection path.
    if let Some(Fixture::Inline(shape)) = &fixture {
        store_paths(shape)?;
    }
    for (here, collection, _, _) in &counts {
        if !collection_path(collection) {
            return Err(at(
                Step::H8,
                Code::InvalidPath,
                &ptr(here, "collection"),
                format!(
                    "`{}` is not a collection path: an odd number of segments joined by `/`, each 1 to 200 bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`, at most 1,000 bytes",
                    quoted(collection)
                ),
            ));
        }
    }
    let mut store = match &fixture {
        Some(Fixture::Inline(shape)) => store_bodies(shape)?,
        _ => Store::new(),
    };
    expect.documents = counts
        .into_iter()
        .map(|(_, collection, filter, count)| DocumentCount {
            collection: collection.to_string(),
            filter,
            count,
        })
        .collect();

    let of = if agent_pack == surface.pack() {
        match agents.get(agent_name) {
            Some(Some(kind)) => AgentOf::Kind(kind.clone()),
            Some(None) => AgentOf::Unread,
            None => {
                let there: Vec<String> = agents
                    .keys()
                    .map(|a| format!("`{}/{a}`", surface.pack()))
                    .collect();
                AgentOf::Unknown(format!(
                    "the pack has no agent `{}`: its agents are {}",
                    quoted(agent_name),
                    if there.is_empty() {
                        "none".to_string()
                    } else {
                        there.join(", ")
                    }
                ))
            }
        }
    } else {
        AgentOf::Unknown(format!(
            "`{}` is an agent of the pack `{}`: an eval runs an agent of its own pack, `{}`",
            quoted(agent),
            quoted(agent_pack),
            surface.pack()
        ))
    };
    let mut case = EvalCase {
        agent: agent.to_string(),
        request,
        fixture: Store::new(),
        fixture_file: None,
        page,
        expect,
        trials: u32::try_from(trials).unwrap_or(u32::MAX),
        pass: u32::try_from(pass).unwrap_or(u32::MAX),
        tiers,
    };
    // H10, H11, H13 to H15.
    surface.eval(&mut case, &of)?;

    // H16: the fixture's file.
    if let Some(Fixture::File(reference)) = fixture {
        let path = fixture_path(reference)
            .map_err(|m| at(Step::H16, Code::InvalidReference, "/fixture/file", m))?;
        store = fixture_file(files, &path, settings)?;
        case.fixture_file = Some(path);
    }
    case.fixture = store;
    Ok(case)
}

/// The store the fixture's file at `path` holds (step `H16`): the file is
/// there (`missing_reference`), and its whole text is a store of section
/// 7.2's shape whose documents the store takes (`invalid_document`, the
/// message naming the place in the file).
fn fixture_file(files: &Files, path: &str, settings: &Settings) -> Result<Store, Fail> {
    let here = "/fixture/file";
    let Some(bytes) = files.get(path) else {
        return Err(at(
            Step::H16,
            Code::MissingReference,
            here,
            format!("`{}` names no file of the pack", quoted(path)),
        ));
    };
    let invalid = |why: String| {
        at(
            Step::H16,
            Code::InvalidDocument,
            here,
            format!("`{}` is not a fixture: {why}", quoted(path)),
        )
    };
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("it is not UTF-8".into()))?;
    let node = doc::read(text, Step::H16, settings.json_nesting)
        .map_err(|f| invalid(format!("{}: {}", f.at, f.message)))?;
    let inner = |f: Fail| invalid(format!("{}: {}", f.at, f.message));
    let shape = store_shape(&node, "", Step::H16).map_err(inner)?;
    store_paths(&shape).map_err(inner)?;
    store_bodies(&shape).map_err(inner)
}
