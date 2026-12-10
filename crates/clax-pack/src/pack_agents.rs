//! An agent, or a variant of one, resolved against the files of its
//! pack's hash (Pack API reference 5, 5.5, 6.5 and 11.2): what
//! a run of it holds, its tier and its limits, or the refusal of its
//! start (`unknown_agent`, `agent_stale`, `agent_widens`,
//! `invalid_settings`). A pure function of those files, the variant as
//! written and what the environment allows; reading them is the caller's.
//!
//! The operations a run of an agent holds are the operations of the pack's
//! surface that its kind's `@allow` and the agent's `allow` both match:
//! *B*. A pattern of the agent's that the kind does not cover adds
//! nothing (5.1). For a variant, the run holds the operations of *B* that
//! its `allow` matches, and each of its patterns must match one of *B*
//! (6.5 rule 2). The starter's narrows further where the run is started.
//!
//! Who may start it is its `start` level (the base's, or a variant's at or
//! above it): the caller's level on the clax is compared with it where
//! the run is started.

use crate::Text;
use crate::entries::LibraryTest;
use crate::entries::{Agent, Files, Limits, read_agent};
use crate::eval_case::{AgentOf, EvalCase};
use crate::refusal::{Code, Fail};
use crate::settings::Settings;
use crate::surface::{PackSurface, read_surface};
use crate::variant::Variant;
use crate::version::Version;
use clax_core::config::ModelTier;
use clax_core::db::Level;
use clax_surface::json::quoted;
use clax_surface::{Definition, Pattern, Reserved, RunScope};
use std::collections::BTreeMap;

/// The codes a start refuses with (reference 11.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartCode {
    /// S1: no agent of the current version's pack by that name.
    UnknownAgent,
    /// S2: a variant's pattern matches nothing its base allows.
    AgentStale,
    /// S3: a variant's tier or a limit is above its base's, or its start
    /// level below its base's.
    AgentWidens,
    /// S4: a tier this Clax does not have, or a limit beyond its own.
    InvalidSettings,
    /// S6: the base's pack is left out of new runs on this build: its
    /// tests are decided failed here (reference 9.2).
    TestsFailed,
    /// S7: the base's pack is left out of new runs on this build until its
    /// tests pass here. Not yet run on this build: they are being run, and
    /// the same start may pass once they pass. Kept inconclusive: nothing
    /// runs them again until the pack is fixed and published again
    /// (reference 9.2).
    TestsInconclusive,
}

impl StartCode {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            StartCode::UnknownAgent => "unknown_agent",
            StartCode::AgentStale => "agent_stale",
            StartCode::AgentWidens => "agent_widens",
            StartCode::InvalidSettings => clax_surface::wire::CODE_INVALID_SETTINGS,
            StartCode::TestsFailed => "tests_failed",
            StartCode::TestsInconclusive => "tests_inconclusive",
        }
    }
}

/// A start refused: its code, and what it names (the agent or variant,
/// the field, what is allowed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartRefused {
    pub code: StartCode,
    pub message: String,
}

impl std::fmt::Display for StartRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

fn refused(code: StartCode, message: impl Into<String>) -> StartRefused {
    StartRefused {
        code,
        message: message.into(),
    }
}

/// What this Clax allows a run (reference 5.5): the tiers it has a model
/// for, and its own limits, the bounds of any agent's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    /// The tiers that name a model here.
    pub tiers: Vec<ModelTier>,
    pub max_steps: u64,
    pub max_run_credits: u64,
    pub max_run_minutes: u64,
}

/// An agent file of a pack hash, read from the hash's recorded files.
#[derive(Clone, Debug)]
pub struct ApprovedAgent {
    /// The pack's surface at that hash.
    pub surface: Definition,
    /// The agent, as its file says.
    pub agent: Agent,
    /// Its words, inline or from their file.
    pub words: String,
    /// The SHA-256 of the agent file's bytes (lowercase hex).
    pub sha256: String,
}

/// The agent `agent` of the pack `pack`, from `files`, the text an
/// recorded for the pack's hash, by path from the pack's directory.
/// `Ok(None)` when it has no such agent file.
///
/// # Errors
/// The recorded files do not read as a pack that passed its check (they did
/// when their version was published): a message for the log, never a refusal of the
/// caller's.
pub fn agent_of_hash(
    pack: &str,
    agent: &str,
    files: &BTreeMap<String, String>,
    reserved: &Reserved,
    settings: &Settings,
) -> Result<Option<ApprovedAgent>, String> {
    let Some(text) = files.get(&format!("agents/{agent}.json")) else {
        return Ok(None);
    };
    let surface_text = files
        .get("surface.d.ts")
        .ok_or("the recorded files have no surface.d.ts")?;
    let surface =
        read_surface(pack, surface_text, reserved, settings).map_err(|f| f.to_string())?;
    let version = files
        .get("pack.json")
        .and_then(|m| serde_json::from_str::<serde_json::Value>(m).ok())
        .and_then(|m| m["clax_pack"].as_str().and_then(Version::parse))
        .ok_or("the recorded pack.json names no Pack API version")?;
    let bytes: Files = files
        .iter()
        .map(|(p, t)| (p.clone(), t.as_bytes().to_vec()))
        .collect();
    let read = read_agent(text, version, settings, &bytes, &Kinds(&surface))
        .map_err(|f: Fail| f.to_string())?;
    let words = match &read.words {
        Text::Inline(s) => s.clone(),
        Text::File { path, .. } => files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("the recorded files have no {path}"))?,
    };
    Ok(Some(ApprovedAgent {
        surface,
        agent: read,
        words,
        sha256: clax_core::audit::sha256_hex(text.as_bytes()),
    }))
}

/// A surface as an agent file's check asks it.
struct Kinds<'a>(&'a Definition);

impl PackSurface for Kinds<'_> {
    fn matches_any(&self, pattern: &Pattern) -> bool {
        self.0.operations().any(|op| pattern.matches(op.name))
    }

    fn kind(&self, kind: &str) -> Result<(), String> {
        self.0
            .kind(kind)
            .map(|_| ())
            .ok_or_else(|| format!("`{}` is not a kind of `{}`", quoted(kind), self.0.name()))
    }

    fn library_operation(&self, _test: &str) -> Result<(), (Code, String)> {
        Ok(())
    }

    fn case(&self, _case: &LibraryTest) -> Result<(), Fail> {
        Ok(())
    }

    fn pack(&self) -> &str {
        self.0.name()
    }

    fn eval(&self, _case: &mut EvalCase, _agent: &AgentOf) -> Result<(), Fail> {
        Ok(())
    }
}

/// What a run of an agent or a variant is: its operations, tier and
/// limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The kind, its name in the pack's surface.
    pub kind: String,
    /// *B*: the operations the base agent holds, by their dotted names
    /// (`board.move`), in declaration order: what the system prompt
    /// declares.
    pub base_ops: Vec<String>,
    /// The operations the run holds, of *B*, in the same order.
    pub ops: Vec<String>,
    pub tier: ModelTier,
    /// The run's own limits: the variant's where it gives one, else the
    /// base's.
    pub limits: Limits,
    /// The lowest db level whose caller may start it: the variant's where
    /// it gives one (never below its base's), else the base's.
    pub start: Level,
}

/// The tier named `name` (`default` when `None`), when it is one this
/// Clax has: else `invalid_settings` naming `who` and what it has.
fn tier_of(name: Option<&str>, who: &str, env: &Environment) -> Result<ModelTier, StartRefused> {
    let name = name.unwrap_or("default");
    match ModelTier::parse(name).filter(|t| env.tiers.contains(t)) {
        Some(t) => Ok(t),
        None => {
            let has: Vec<&str> = env.tiers.iter().map(|t| t.as_str()).collect();
            Err(refused(
                StartCode::InvalidSettings,
                format!(
                    "{who}: /model: this Clax has no model tier `{}`; it has {}",
                    quoted(name),
                    if has.is_empty() {
                        "none".to_string()
                    } else {
                        has.join(", ")
                    }
                ),
            ))
        }
    }
}

/// Each limit by its name, the agent's and this Clax's.
fn limits_of(l: &Limits, env: &Environment) -> [(&'static str, Option<u64>, u64); 3] {
    [
        ("max_steps", l.max_steps.map(u64::from), env.max_steps),
        (
            "max_run_credits",
            l.max_run_credits.map(u64::from),
            env.max_run_credits,
        ),
        (
            "max_run_minutes",
            l.max_run_minutes.map(u64::from),
            env.max_run_minutes,
        ),
    ]
}

/// The run of `base`, the agent `name` (`<pack>/<agent>`), narrowed by
/// `variant` (the variant at `path`) when there is one, under `env`: the
/// checks of reference 6.5 and 5.5, in this order: a variant's patterns
/// against *B* (`agent_stale`), its tier against the base's
/// (`agent_widens`; a tier that is none of Clax's, `invalid_settings`),
/// each of its limits against the base's when the base gives one
/// (`agent_widens`) and else against this Clax's (`invalid_settings`),
/// then the base's own tier and limits against this Clax's
/// (`invalid_settings`). Each refusal names the agent or the variant, the
/// field, and what is allowed.
///
/// # Errors
/// The first refusal, in that order.
pub fn resolve(
    name: &str,
    base: &ApprovedAgent,
    variant: Option<(&str, &Variant)>,
    env: &Environment,
) -> Result<Resolved, StartRefused> {
    let a = &base.agent;
    let ops = base
        .surface
        .run_operations(&a.kind, &RunScope::default())
        .ok_or_else(|| {
            refused(
                StartCode::UnknownAgent,
                format!("{name}: its kind `{}` is not of its pack", a.kind),
            )
        })?;
    let base_ops: Vec<String> = ops
        .granted
        .iter()
        .filter(|op| a.allow.iter().any(|p| p.matches(op)))
        .map(|op| (*op).to_string())
        .collect();
    let mut held = base_ops.clone();
    let mut tier_name = a.model.as_deref();
    let mut limits = a.limits;
    let mut start = a.start;
    if let Some((path, v)) = variant {
        if let Some(allow) = &v.allow {
            let stale: Vec<String> = allow
                .iter()
                .filter(|p| !base_ops.iter().any(|op| p.matches(op)))
                .map(|p| format!("`{p}`"))
                .collect();
            if !stale.is_empty() {
                return Err(refused(
                    StartCode::AgentStale,
                    format!(
                        "{path}: /allow: {} {} no operation its base `{name}` allows; it allows {}",
                        stale.join(", "),
                        if stale.len() == 1 { "matches" } else { "match" },
                        listed(&base_ops)
                    ),
                ));
            }
            held.retain(|op| allow.iter().any(|p| p.matches(op)));
        }
        if let Some(m) = &v.model {
            let mine = tier_of(Some(m), path, env)?;
            let theirs = tier_of(a.model.as_deref(), name, env)?;
            if mine > theirs {
                return Err(refused(
                    StartCode::AgentWidens,
                    format!(
                        "{path}: /model: `{mine}` is above its base's tier, `{theirs}`; a variant's tier is at most its base's"
                    ),
                ));
            }
            tier_name = Some(m);
        }
        if let Some(mine) = v.start {
            if mine < a.start {
                return Err(refused(
                    StartCode::AgentWidens,
                    format!(
                        "{path}: /start: `{}` is below its base's level, `{}`; a variant may raise who starts it, never lower it",
                        mine.as_str(),
                        a.start.as_str()
                    ),
                ));
            }
            start = mine;
        }
        let given = limits_of(&v.limits, env);
        let own = limits_of(&a.limits, env);
        for ((field, mine, instance), (_, theirs, _)) in given.into_iter().zip(own) {
            let Some(mine) = mine else { continue };
            match theirs {
                Some(theirs) if mine > theirs => {
                    return Err(refused(
                        StartCode::AgentWidens,
                        format!(
                            "{path}: /limits/{field}: {mine} is above its base's, {theirs}; a variant's limit is at most its base's"
                        ),
                    ));
                }
                None if mine > instance => {
                    return Err(refused(
                        StartCode::InvalidSettings,
                        format!("{path}: /limits/{field}: {mine} is above this Clax's, {instance}"),
                    ));
                }
                _ => {}
            }
        }
        limits = Limits {
            max_steps: v.limits.max_steps.or(a.limits.max_steps),
            max_run_credits: v.limits.max_run_credits.or(a.limits.max_run_credits),
            max_run_minutes: v.limits.max_run_minutes.or(a.limits.max_run_minutes),
        };
    }
    tier_of(a.model.as_deref(), name, env)?;
    for (field, theirs, instance) in limits_of(&a.limits, env) {
        if let Some(theirs) = theirs
            && theirs > instance
        {
            return Err(refused(
                StartCode::InvalidSettings,
                format!("{name}: /limits/{field}: {theirs} is above this Clax's, {instance}"),
            ));
        }
    }
    Ok(Resolved {
        kind: a.kind.clone(),
        base_ops,
        ops: held,
        tier: tier_of(tier_name, name, env)?,
        limits,
        start,
    })
}

fn listed(ops: &[String]) -> String {
    if ops.is_empty() {
        return "none".to_string();
    }
    ops.iter()
        .map(|o| format!("`{o}`"))
        .collect::<Vec<_>>()
        .join(", ")
}
