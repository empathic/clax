//! Resolving the agent a run of a pack's agent is of (Pack API reference
//! 5.5, 6.5, 6.6 and 11.2): `<pack>/<agent>`, an agent file of a pack of
//! the clax, or `clax:agents/<name>`, a variant of one. What a run needs is
//! answered ([`ResolvedAgent`]: the kind, the operations it holds, its
//! tier and limits, its words and the hashes of its pieces), or the
//! refusal of its start ([`StartRefusal`]). Nothing here starts a run.
//!
//! - **Which hash.** An agent is read from the files recorded for its
//!   pack's hash (`clax_store::Store::pack_text`), never from the clax's
//!   files as they are now, and only from a hash a new run may bind:
//!   [`bindable_pack`], the one function that chooses it (the current
//!   version's; a resumed run keeps the hash its binding pinned). A pack
//!   the current version does not carry has none: its agents are
//!   `unknown_agent`.
//! - **A variant** is read as `caller` reads the document
//!   `clax:agents/<name>` (the clax's own db rules), checked again as a
//!   write is (`clax_pack::variant::check_write`, so a document written
//!   before writes were checked is `unknown_agent`), and its base is
//!   resolved as an agent is, never as another variant. Its JSON bytes
//!   and their SHA-256 are kept with what is resolved ([`PinnedVariant`]),
//!   so a run started from it never reads the document again.
//! - **Who pays and what is granted** are not decided here: a variant
//!   grants nothing, and the run holds at most the operations of its
//!   base.

use clax_core::ArtifactId;
use clax_core::config::ModelTier;
use clax_core::db::Caller;
use clax_core::packs::Bindable;
use clax_http::state::AppState;
use clax_pack::pack_agents::{Environment, StartCode, StartRefused, agent_of_hash, resolve};
use clax_pack::text::{NameOf, name_ok};
use clax_pack::{Limits, Settings, VARIANTS, Variant};
use clax_store::Store;
use clax_store::app_data::{AppDataOp, WireCaller};
use clax_store::pack_runs::RunPack;

/// A variant as a run is started from it: the copy that run keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedVariant {
    /// `clax:agents/<name>`.
    pub path: String,
    /// The document's version when it was read.
    pub version: u64,
    /// Its JSON as the store holds it.
    pub json: String,
    /// The SHA-256 of `json` (lowercase hex).
    pub sha256: String,
    /// Its own words, when it has any.
    pub words: Option<String>,
    /// Who wrote the version read: the document's recorded authors, every
    /// writer since it was created, as the store keeps them (`*owner`, a
    /// person's public ID, `*unconnected`), in the order they first wrote.
    pub authors: Vec<String>,
}

/// The code of a start whose variant is no longer at the version its
/// starter chose: the starter reads it again and chooses.
pub const CODE_STALE_VERSION: &str = "stale_version";

/// What a run of an agent, or of a variant of one, is.
#[derive(Clone, Debug)]
pub struct ResolvedAgent {
    /// The base agent's pack, at the hash a new run binds.
    pub pack: RunPack,
    /// The base agent's name in its pack.
    pub agent: String,
    /// The run's kind, `<pack>.<kind>`.
    pub kind: String,
    /// The pack's surface at the bound hash, which declares the kind.
    pub surface: clax_surface::Definition,
    /// The operations the base agent holds (*B*), as its system prompt
    /// declares them.
    pub base_ops: Vec<String>,
    /// The operations the run holds, of *B*: narrowed by the variant, and
    /// still to be narrowed by the starter's `allow`.
    pub ops: Vec<String>,
    pub tier: ModelTier,
    pub limits: Limits,
    /// The lowest db level whose caller may start it: its agent file's
    /// `start`, or its variant's (`crate::bot::may_start` compares them).
    pub start: clax_core::db::Level,
    /// The base agent's words.
    pub words: String,
    /// The SHA-256 of the base agent's file at the pack's hash, which
    /// names the file the binding pins; the prompt's `agent:` piece is the
    /// hash of the block as sent (`clax_bot::prompt::agent_block`).
    pub agent_sha256: String,
    pub variant: Option<PinnedVariant>,
    /// The files that hold the base agent's words, from the clax's root
    /// ([`words_paths`]).
    pub words_paths: Vec<String>,
}

impl ResolvedAgent {
    /// `<pack>/<agent>`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}/{}", self.pack.name, self.agent)
    }

    /// The agent's words a run's prompt is made with
    /// (`clax_bot::prompt::System`): the base's, and the variant's.
    #[must_use]
    pub fn words(&self) -> clax_bot::prompt::AgentWords {
        clax_bot::prompt::AgentWords {
            name: self.name(),
            words: self.words.clone(),
            variant: self
                .variant
                .as_ref()
                .map(|v| clax_bot::prompt::VariantWords {
                    path: v.path.clone(),
                    sha256: v.sha256.clone(),
                    words: v.words.clone(),
                }),
        }
    }
}

/// Why an agent does not resolve.
#[derive(Debug)]
pub enum StartRefusal {
    /// One of the reference's S1 to S4.
    Refused(StartRefused),
    /// The variant is no longer at the version the starter chose
    /// ([`CODE_STALE_VERSION`]): someone wrote it since. One that is gone,
    /// or that the starter cannot read, is `unknown_agent` as a missing
    /// one is, so the refusal tells no one of a document they cannot see.
    Stale { path: String, current: u64 },
    /// The store's, or a host's.
    Store(clax_core::CoreError),
}

impl From<clax_core::CoreError> for StartRefusal {
    fn from(e: clax_core::CoreError) -> StartRefusal {
        StartRefusal::Store(e)
    }
}

fn unknown(message: impl Into<String>) -> StartRefusal {
    StartRefusal::Refused(StartRefused {
        code: StartCode::UnknownAgent,
        message: message.into(),
    })
}

/// The hash of pack `name` on `aid` a new run of one of its agents
/// binds: the current version's, when it carries the pack, and whether it
/// binds on this build ([`crate::routes::bot::pack_binds`], as a thread
/// run asks it: only once its tests passed here; with no result here, they
/// are started in the background). A resumed run keeps the hash its binding
/// pinned and never asks this.
///
/// # Errors
/// The store's; the version check's.
pub fn bindable_pack(
    st: &Store,
    aid: &ArtifactId,
    name: &str,
) -> clax_core::Result<Option<(RunPack, Bindable)>> {
    let Some(p) = st.current_packs(aid)?.into_iter().find(|p| p.name == name) else {
        return Ok(None);
    };
    let binds = crate::routes::bot::pack_binds(st, aid, &p)?;
    Ok(Some((p, binds)))
}

/// What a refused start of one of pack `name`'s agents, or a page's
/// registration for it, says when the clax's current version carries no
/// such pack.
#[must_use]
pub fn no_pack(name: &str) -> String {
    format!("this clax's current version has no pack `{name}`")
}

/// Why the pack `name` at `hash` binds into no new run on this build, as a
/// refusal says it (`binds` is not [`Bindable::Binds`]): failed (its tests,
/// or this build's static checks), publish a version that passes them; no
/// result yet, they are being run, so `again` (`start it again`,
/// `register again`) once they pass; kept inconclusive, no request runs
/// them again, so fix the cases and publish the pack again.
#[must_use]
pub fn not_bound(name: &str, hash: &str, binds: Bindable, again: &str) -> String {
    match binds {
        Bindable::Failed => format!(
            "the pack `{name}` at {hash} failed its tests or this build's checks of it, so no new \
             run binds it; publish a version whose pack passes them"
        ),
        Bindable::Undecided | Bindable::Binds => format!(
            "the tests of the pack `{name}` at {hash} have not passed on this build of Clax, so \
             no new run binds it; they are being run now: {again} once they pass"
        ),
        Bindable::Inconclusive => format!(
            "the tests of the pack `{name}` at {hash} could not be decided on this build of Clax \
             (a case ran out of CPU or memory, or was not reached in the suite's time), so no new \
             run binds it, and no request runs them again, only a publish of the clax: fix its \
             cases so they pass and publish the pack again"
        ),
    }
}

/// What this Clax allows a run: the tiers it has a model for, and its
/// own limits.
pub(crate) fn environment(s: &clax_bot::RunSettings) -> Environment {
    Environment {
        tiers: ModelTier::ALL
            .into_iter()
            .filter(|t| s.model(*t).is_ok())
            .collect(),
        max_steps: u64::from(s.max_steps),
        max_run_credits: s.max_run_credits,
        max_run_minutes: u64::from(s.max_run_minutes),
    }
}

/// The agent `name` of the clax `aid` as `caller` starts it: see the
/// [module docs](self). For a variant, `version` is the version of the
/// document the starter chose, and the variant resolves only at it: a
/// variant is a shared document under the clax's db rules, which another
/// writer may change, so a start pinned by version runs exactly what its
/// starter saw. `version` is not read for an agent of a pack.
///
/// # Errors
/// `unknown_agent` for a name that is neither form, a pack the current
/// version does not carry, a hash with no such agent file, a variant `caller` cannot
/// read or that is not one; [`StartRefusal::Stale`] for a variant not at
/// `version`; `agent_stale`, `agent_widens` and
/// `invalid_settings` as [`clax_pack::pack_agents::resolve`] says; the
/// store's.
pub async fn resolve_agent(
    state: &AppState,
    aid: &ArtifactId,
    name: &str,
    version: Option<u64>,
    caller: &Caller,
) -> Result<ResolvedAgent, StartRefusal> {
    let variant = match name
        .strip_prefix(VARIANTS)
        .and_then(|r| r.strip_prefix('/'))
    {
        Some(id) => Some(read_variant(state, aid, id, version, caller).await?),
        None => None,
    };
    let (pack, agent) = match &variant {
        Some((_, v)) => (v.pack.clone(), v.agent.clone()),
        None => name
            .split_once('/')
            .filter(|(p, a)| name_ok(p, NameOf::Pack) && name_ok(a, NameOf::Agent))
            .map(|(p, a)| (p.to_string(), a.to_string()))
            .ok_or_else(|| {
                unknown(format!(
                    "`{}` is neither `<pack>/<agent>` nor `{VARIANTS}/<name>`",
                    clax_surface::json::quoted(name)
                ))
            })?,
    };
    let base_name = format!("{pack}/{agent}");
    let (aid2, pack2) = (aid.clone(), pack.clone());
    let (bound, texts, settings, why) = state
        .store
        .call(move |st| {
            let bound = bindable_pack(st, &aid2, &pack2)?;
            let (texts, why) = match &bound {
                Some((b, binds)) if binds.binds() => (st.pack_text(&b.hash)?, None),
                Some(_) => (None, None),
                None => (None, Some(no_pack(&pack2))),
            };
            Ok((bound, texts, clax_bot::RunSettings::from_store(st)?, why))
        })
        .await?;
    let bound = match bound {
        None => {
            return Err(unknown(format!("{base_name}: {}", why.unwrap_or_default())));
        }
        Some((b, Bindable::Binds)) => b,
        Some((b, binds)) => {
            return Err(StartRefusal::Refused(StartRefused {
                code: if binds == Bindable::Failed {
                    StartCode::TestsFailed
                } else {
                    StartCode::TestsInconclusive
                },
                message: format!(
                    "{base_name}: {}",
                    not_bound(&pack, &b.hash, binds, "start it again")
                ),
            }));
        }
    };
    let Some(texts) = texts else {
        return Err(unknown(format!(
            "{base_name}: the files of the pack `{pack}` at its hash are not recorded"
        )));
    };
    let reserved = clax_surface::Reserved::of(&[clax_bot::api::definition()]);
    let base = agent_of_hash(&pack, &agent, &texts.files, &reserved, &Settings::default())
        .map_err(|e| {
            StartRefusal::Store(clax_core::CoreError::Corrupt {
                artifact_id: format!("{} ({e})", aid.as_str()),
                column: "pack_texts.files_json",
                version: None,
            })
        })?
        .ok_or_else(|| {
            unknown(format!(
                "{base_name}: the pack `{pack}` has no agent `{agent}`"
            ))
        })?;
    let r = resolve(
        &base_name,
        &base,
        variant.as_ref().map(|(p, v)| (p.path.as_str(), v)),
        &environment(&settings),
    )
    .map_err(StartRefusal::Refused)?;
    let words_paths = words_paths(&pack, &agent, &base.agent.words);
    Ok(ResolvedAgent {
        kind: format!("{pack}.{}", r.kind),
        surface: base.surface.clone(),
        pack: bound,
        agent,
        base_ops: r.base_ops,
        ops: r.ops,
        tier: r.tier,
        limits: r.limits,
        words_paths,
        start: r.start,
        words: base.words,
        agent_sha256: base.sha256,
        variant: variant.map(|(p, _)| p),
    })
}

/// The files of a clax that hold the words of the agent `agent` of the
/// pack `pack`, from the clax's root: its agent file
/// (`packs/<pack>/agents/<agent>.json`) and, when `words` names a file,
/// that file.
#[must_use]
pub fn words_paths(pack: &str, agent: &str, words: &clax_pack::Text) -> Vec<String> {
    let mut paths = vec![format!("packs/{pack}/agents/{agent}.json")];
    if let clax_pack::Text::File { path, .. } = words {
        paths.push(format!("packs/{pack}/{path}"));
    }
    paths
}

/// `words_by` for each group of [`words_paths`] in `groups`: the version
/// of `id` at or below `n` that last wrote the agent's words, and who
/// published it, `{version, kind: "person" | "agent" | "claxbot", run?}`
/// (`clax_store::Store::files_written_by`, which says how far it reads);
/// `null` when that is not known (a file with no recorded hash).
///
/// # Errors
/// The store's.
pub fn words_by(
    st: &Store,
    id: &ArtifactId,
    n: u32,
    groups: &[Vec<String>],
) -> clax_core::Result<Vec<serde_json::Value>> {
    Ok(st
        .files_written_by(id, n, groups)?
        .into_iter()
        .map(|w| serde_json::to_value(w).unwrap_or(serde_json::Value::Null))
        .collect())
}

/// The variant `id` of `aid`, as `caller` reads it, at `version` when one
/// is given, and its copy.
async fn read_variant(
    state: &AppState,
    aid: &ArtifactId,
    id: &str,
    version: Option<u64>,
    caller: &Caller,
) -> Result<(PinnedVariant, Variant), StartRefusal> {
    let path = format!("{VARIANTS}/{id}");
    if !name_ok(id, NameOf::Variant) {
        return Err(unknown(format!("{path}: not a variant's name")));
    }
    let aid2 = aid.clone();
    let caps = state
        .store
        .call(move |st| st.doc_capabilities(&aid2))
        .await?;
    let op = AppDataOp::Get {
        caps,
        path: path.clone(),
        caller: WireCaller::from(caller),
    };
    // The Worker's store host is not `Send` (`clax_rt::sendable`).
    let doc = match clax_rt::sendable(state.app_data.call(aid, op)).await {
        Ok(reply) => reply.into_doc()?,
        // An artifact with no store holds no variant.
        Err(clax_core::CoreError::NotFound) => None,
        Err(e) => return Err(e.into()),
    };
    let Some((doc, authors)) = doc else {
        return Err(unknown(format!("{path}: no such variant")));
    };
    if let Some(pinned) = version
        && doc.version != pinned
    {
        return Err(StartRefusal::Stale {
            path,
            current: doc.version,
        });
    }
    let v = clax_pack::variant::check_write(VARIANTS, id, &doc.data, &Settings::default())
        .map_err(|f| unknown(format!("{path}: not a valid variant: {f}")))?
        .ok_or_else(|| unknown(format!("{path}: not a variant")))?;
    let json = doc.data.to_string();
    Ok((
        PinnedVariant {
            sha256: clax_core::audit::sha256_hex(json.as_bytes()),
            path,
            version: doc.version,
            json,
            words: v.words.clone(),
            authors: authors
                .iter()
                .map(|a| a.token().unwrap_or("system").to_string())
                .collect(),
        },
        v,
    ))
}

/// The run's bindings: its pack's, pinned to the current version's hash with its
/// agent ([`clax_bot::library::agent_binding`]) and the operations it
/// holds (`held`: its library's, and those the open page answers), naming
/// the page that started it when one did
/// ([`clax_bot::library::page_scope`]); the skills it is told of for
/// them, when there are any; its long-lived state, when it is started on
/// one. Never Clax's own surface: no run of a clax's agent edits the clax.
///
/// For an eval's trial (`fixture`), the pack's binding names the trial
/// ([`clax_bot::library::fixture_binding`]): its documents are the
/// trial's scratch store, and the operations the open page answers are
/// the case's script's to answer.
///
/// # Errors
/// The pack's tree does not read (`internal`); the store's.
pub(crate) fn bindings_of(
    st: &Store,
    aid: &ArtifactId,
    resolved: &ResolvedAgent,
    held: Vec<String>,
    kept: Option<&str>,
    page: Option<&str>,
    fixture: Option<&clax_bot::library::Fixture>,
) -> clax_core::Result<clax_store::bot_runs::Bindings> {
    let p = &resolved.pack;
    let pin = clax_bot::library::PackPin {
        artifact: aid.as_str().to_string(),
        name: p.name.clone(),
        hash: p.hash.clone(),
        version: p.version,
        data: p.data,
    };
    let agent = clax_bot::library::AgentPin {
        name: resolved.agent.clone(),
        sha256: resolved.agent_sha256.clone(),
        declares: resolved.base_ops.clone(),
        limits: clax_bot::surface::SurfaceLimits {
            max_effects: None,
            max_steps: resolved.limits.max_steps,
            max_run_minutes: resolved.limits.max_run_minutes,
            max_run_credits: resolved.limits.max_run_credits.map(u64::from),
        },
        tier: Some(resolved.tier.as_str().to_string()),
        variant: resolved
            .variant
            .as_ref()
            .map(|v| clax_bot::library::VariantPin {
                path: v.path.clone(),
                version: v.version,
                sha256: v.sha256.clone(),
            }),
    };
    // The pack with the packs its library calls (reference 8.10), at the
    // hashes its version records: a pack that depends on another reads
    // only with it.
    let tree = clax_bot::library::read_tree(st, &pin).map_err(|why| {
        clax_core::CoreError::invalid(
            "internal",
            format!("the pack {} does not read: {why}", p.name),
        )
    })?;
    let pack = tree
        .pack(&p.name)
        .cloned()
        .ok_or(clax_core::CoreError::NotFound)?;
    // Every operation of the pack's surface is answered: by its library,
    // or by an open page (`clax_bot::page_calls`).
    let held: Vec<String> = held
        .into_iter()
        .filter(|op| pack.surface.operation(op).is_some())
        .collect();
    let mut binding = match fixture {
        Some(f) => clax_bot::library::fixture_binding(&pin, &agent, f, held.clone()),
        None => clax_bot::library::agent_binding(&pin, &agent, held.clone()),
    };
    if let Some(registration) = page {
        let mut scope = binding.scope().clone();
        clax_bot::library::page_scope(&mut scope, registration);
        binding = clax_store::bot_runs::StoredBinding::bound(
            binding.surface().to_string(),
            binding.hash().map(str::to_string),
            None,
            None,
            scope,
            held.clone(),
        );
    }
    let mut all = vec![binding];
    let told = clax_bot::skills::skills_told(&pack, &p.hash, &held);
    all.extend(clax_bot::skills::skills_binding(told));
    if let Some(name) = kept {
        all.push(clax_store::bot_runs::StoredBinding::kept(
            aid.as_str(),
            name,
        ));
    }
    clax_store::bot_runs::Bindings::bound(all)
        .map_err(|e| clax_core::CoreError::invalid("run_invalid", format!("{e:?}")))
}
