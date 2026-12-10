//! A clax's packs' skills, as a run reaches them: the core surface
//! `skills` (`src/skills.d.ts`, [`SkillsProvider`]), whose one operation,
//! `clax.skills.read(name)`, answers the text of a skill the run was told
//! of (the packs design, section 5, "Skills"; the Pack API reference,
//! section 4).
//!
//! - **Which skills a run is told of** is fixed when the run is made
//!   ([`skills_told`], reference 4.3): of each pack bound into it by
//!   hash, those with an `about` pattern that matches an operation the
//!   pack's binding holds. The listing is kept in the run's binding of
//!   [`SKILLS_SURFACE`] ([`skills_binding`]), in its scope (`{"skills":
//!   [{"name", "pack", "hash", "description"}]}`, [`listing_of`]), packs
//!   in name order and each pack's skills in name order. A run told of
//!   none has no such binding, and so no `clax.skills`.
//! - **A skill is named `<pack>/<skill>`** (`board/wip-limits`,
//!   reference 4.4), its pack's name and its file's, as an agent is
//!   named: in the listing, the prompt and the read's answer. Two packs'
//!   skills never share a name. A bare name is no skill's: its read is
//!   `not_found`, naming the qualified name it would be.
//! - **Its text is read on demand**, from the files recorded under the
//!   hash the listing names (`pack_texts`), never from the
//!   clax's current version: a version published while the run goes on
//!   changes nothing it reads. The read is a journaled call like any
//!   other, counted against the script's calls; a step run again is
//!   answered from the journal.
//! - **The gate** is the library's (`crate::library::RunGate`, reference
//!   9.1): the run's person still reaches the clax and a version of the
//!   clax carries the hash the run is pinned to, asked before each read; a refusal is
//!   journaled as the call's outcome.
//! - **The text is data**: it comes back as the answer of a call, as a
//!   document's `data` does, and `src/skills.d.ts`'s doc comment, the
//!   section the prompt gives the surface, says so.
//! - **Clax's own guides** ([`builtin`]) are skills of the reserved pack
//!   name `clax` (`clax/packs`), built into the program: every run of
//!   Clax's own kind that may edit a draft is bound to this surface
//!   ([`guides_binding`]) and reads them by name, with no listing and no
//!   gate; the prompt's section on what a page can do names them. A read
//!   answers the text with the hash it is read by: the pack's hash, or a
//!   guide's own ([`builtin::hash`]).

pub mod builtin;

use clax_store::bot_runs::StoredBinding;
use clax_surface::{Author, Definition, Limits};
use serde_json::{Value, json};
use std::sync::LazyLock;

/// The core surface a run told of a skill is bound to.
pub const SKILLS_SURFACE: &str = "skills";

/// Its one operation, as a run's binding lists it and the journal names
/// it.
pub const OP_READ: &str = "skills.read";

/// The file of the surface [`SkillsProvider`] provides.
pub const SURFACE: &str = include_str!("skills.d.ts");

static DEFINITION: LazyLock<Definition> = LazyLock::new(|| {
    clax_surface::parse(SURFACE, Author::Clax, &Limits::default())
        .unwrap_or_else(|e| panic!("crates/clax-bot/src/skills.d.ts: {e}"))
});

/// The definition of [`SKILLS_SURFACE`], `src/skills.d.ts`.
#[must_use]
pub fn skills_definition() -> &'static Definition {
    &DEFINITION
}

/// One skill a run is told of: its name (`<pack>/<skill>`, the skill's
/// being its file's), the pack it is of, the hash the run is bound to
/// that pack by, and its description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub pack: String,
    pub hash: String,
    pub description: String,
}

/// The listing a binding of [`SKILLS_SURFACE`] keeps in its scope, in its
/// order; none for any other scope.
#[must_use]
pub fn listing_of(scope: &Value) -> Vec<Listed> {
    let Some(list) = scope.get("skills").and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|s| {
            let f = |k: &str| s.get(k).and_then(Value::as_str).map(str::to_string);
            Some(Listed {
                name: f("name")?,
                pack: f("pack")?,
                hash: f("hash")?,
                description: f("description")?,
            })
        })
        .collect()
}

/// The binding of [`SKILLS_SURFACE`] for the skills `told` of the packs a
/// run binds: packs in name order, each pack's skills in name order, on
/// the scope `{"skills": [...]}` with the operation [`OP_READ`]. `None`
/// when there is no skill: the run is bound to no `skills`.
#[must_use]
pub fn skills_binding(mut told: Vec<Listed>) -> Option<StoredBinding> {
    told.sort_by(|a, b| (&a.pack, &a.name).cmp(&(&b.pack, &b.name)));
    let listed: Vec<Value> = told
        .iter()
        .map(|s| {
            json!({"name": s.name, "pack": s.pack, "hash": s.hash, "description": s.description})
        })
        .collect();
    if listed.is_empty() {
        return None;
    }
    Some(StoredBinding::bound(
        SKILLS_SURFACE,
        None,
        None,
        None,
        json!({ "skills": listed }),
        vec![OP_READ.to_string()],
    ))
}

/// The binding of [`SKILLS_SURFACE`] a run of Clax's own kind that may
/// edit a draft has when its stored bindings have none
/// (`crate::registry::Providers::bind`): an empty listing, so that the
/// run reads Clax's own guides ([`builtin`]) alone.
#[must_use]
pub fn guides_binding() -> StoredBinding {
    StoredBinding::bound(
        SKILLS_SURFACE,
        None,
        None,
        None,
        json!({ "skills": [] }),
        vec![OP_READ.to_string()],
    )
}

pub use provider::*;

mod provider {
    use super::{Listed, OP_READ, builtin, listing_of, skills_definition};
    use crate::library::{PackPin, RunGate};
    use crate::surface::{
        Answer, BindingAsStored, Call, End, Fields, RunInfo, StepCx, StepEnd, StepParts,
        StepSession, SurfaceProvider, not_declared, recorded,
    };
    use clax_bot_sandbox::{HostError, MaybeSendSync};
    use clax_pack::ValidPack;
    use clax_store::Store;
    use clax_store::bot_runs::Run;
    use clax_surface::Definition;
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// The skills of `pack`, bound into a run by `hash` with the
    /// operations `held`, that the run is told of (reference 4.3): those
    /// with an `about` pattern that matches one of `held`, in name order,
    /// each named `<pack>/<skill>`.
    #[must_use]
    pub fn skills_told(pack: &ValidPack, hash: &str, held: &[String]) -> Vec<Listed> {
        pack.skills
            .iter()
            .filter(|(_, s)| s.about.iter().any(|p| held.iter().any(|op| p.matches(op))))
            .map(|(name, s)| Listed {
                name: format!("{}/{name}", pack.name),
                pack: pack.name.clone(),
                hash: hash.to_string(),
                description: s.description.clone(),
            })
            .collect()
    }

    /// The description and text of skill `skill` of the pack `name` whose
    /// recorded files are `files`, read as the pack they were
    /// (`crate::library::pack_of`).
    ///
    /// # Errors
    /// Why they cannot be read: the files no longer read as the pack, or
    /// it has no such skill.
    pub fn skill_text(
        name: &str,
        files: &BTreeMap<String, String>,
        skill: &str,
    ) -> Result<(String, String), String> {
        let pack = crate::library::pack_of(name, files)?;
        let s = pack
            .skills
            .get(skill)
            .ok_or_else(|| format!("its recorded files have no skill {skill}"))?;
        let text = pack
            .text(&s.text)
            .ok_or_else(|| format!("its recorded files have no text of skill {skill}"))?;
        Ok((s.description.clone(), text.to_string()))
    }

    /// Where a skill's text comes from, and who may read it: what the
    /// daemon implements over its store ([`StoreSkills`]), and a test
    /// over what it holds.
    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    pub trait SkillSource: MaybeSendSync {
        /// The name of the pack and its files, by path from its
        /// directory, as recorded under `hash`; `None` when nothing is
        /// recorded under it.
        ///
        /// # Errors
        /// A retryable `unavailable` when they cannot be read now.
        async fn files(
            &self,
            hash: &str,
        ) -> Result<Option<(String, BTreeMap<String, String>)>, HostError>;

        /// Whether the run whose row is `row` may still read the skills
        /// of the pack `pin` names: the gate of its library calls
        /// ([`RunGate`], asked for a read).
        ///
        /// # Errors
        /// `forbidden`, or a retryable error when it cannot be told.
        async fn check(&self, row: &Run, pin: &PackPin) -> Result<(), HostError>;
    }

    /// The [`SkillSource`] of a driver that binds no pack: it keeps no
    /// pack's text, so a run reads Clax's own guides alone
    /// ([`super::builtin`]), which no source is asked for.
    pub struct GuidesOnly;

    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    impl SkillSource for GuidesOnly {
        async fn files(
            &self,
            _hash: &str,
        ) -> Result<Option<(String, BTreeMap<String, String>)>, HostError> {
            Ok(None)
        }

        async fn check(&self, _row: &Run, _pin: &PackPin) -> Result<(), HostError> {
            Err(HostError::new(
                "forbidden",
                "this Clax binds no pack, so a run reads no pack's skill",
            ))
        }
    }

    /// The daemon's [`SkillSource`]: the texts its store keeps by hash
    /// (`Store::pack_text`), and the gate of a run's library calls over
    /// its [`crate::library::LibraryEnv`].
    pub struct StoreSkills {
        store: Arc<Store>,
        env: Arc<dyn crate::library::LibraryEnv>,
    }

    impl StoreSkills {
        #[must_use]
        pub fn new(store: Arc<Store>, env: Arc<dyn crate::library::LibraryEnv>) -> StoreSkills {
            StoreSkills { store, env }
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    impl SkillSource for StoreSkills {
        async fn files(
            &self,
            hash: &str,
        ) -> Result<Option<(String, BTreeMap<String, String>)>, HostError> {
            let hash = hash.to_string();
            self.store
                .call(move |st| st.pack_text(&hash))
                .await
                .map(|texts| texts.map(|t| (t.name, t.files)))
                .map_err(|e| {
                    HostError::new(
                        "unavailable",
                        format!("the pack's recorded files could not be read: {e}"),
                    )
                    .retryable()
                })
        }

        async fn check(&self, row: &Run, pin: &PackPin) -> Result<(), HostError> {
            use clax_pack_run::Gate;
            RunGate::new(&*self.env, &self.store, row, pin)
                .check(false)
                .await
        }
    }

    /// The provider of [`super::SKILLS_SURFACE`]: registered once by its
    /// name, and held for each tick of a run as the provider of that
    /// run's row ([`SurfaceProvider::for_run`]).
    pub struct SkillsProvider {
        source: Arc<dyn SkillSource>,
        row: Option<Run>,
    }

    impl SkillsProvider {
        #[must_use]
        pub fn new(source: Arc<dyn SkillSource>) -> SkillsProvider {
            SkillsProvider { source, row: None }
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    impl SurfaceProvider for SkillsProvider {
        fn definition(&self) -> &Definition {
            skills_definition()
        }

        /// No run has `skills.read` but by its binding.
        fn standing(&self, _op: &str) -> bool {
            false
        }

        fn for_run(
            &self,
            row: &Run,
            _binding: &BindingAsStored,
        ) -> Option<Arc<dyn SurfaceProvider>> {
            Some(Arc::new(SkillsProvider {
                source: self.source.clone(),
                row: Some(row.clone()),
            }))
        }

        async fn begin<'s>(
            &'s self,
            cx: StepCx<'s>,
        ) -> clax_core::Result<Box<dyn StepSession + 's>> {
            Ok(Box::new(SkillsSession { provider: self, cx }))
        }

        async fn ending(
            &self,
            _cx: StepCx<'_>,
            _end: &End,
            _result: Option<&Value>,
        ) -> clax_core::Result<Fields> {
            Ok(Fields::new())
        }

        async fn ended(
            &self,
            _run: &RunInfo,
            _end: &End,
            _result: Option<&Value>,
        ) -> Result<(), HostError> {
            Ok(())
        }
    }

    /// A [`SkillsProvider`]'s session: one step's reads.
    struct SkillsSession<'s> {
        provider: &'s SkillsProvider,
        cx: StepCx<'s>,
    }

    /// A failure as the call answers it: one that may pass leaves no row
    /// and the step run again reads again; any other is journaled.
    fn failed(e: HostError) -> Answer {
        if e.retryable {
            Answer::unwritten(e)
        } else {
            Answer::refused(e)
        }
    }

    impl SkillsSession<'_> {
        async fn read(&self, name: &str) -> Result<Value, HostError> {
            // One of Clax's own guides: the program's text, read by any
            // run bound to this surface.
            if let Some(guide) = builtin::guide(name) {
                return Ok(json!({
                    "name": name,
                    "pack": builtin::PACK,
                    "description": guide.description,
                    "text": guide.text,
                    "hash": builtin::hash(guide),
                }));
            }
            let listing = listing_of(&self.cx.binding.scope);
            let not_told = || {
                // A bare name: the qualified names it would be, a guide's
                // among them.
                let guide = (!name.contains('/'))
                    .then(|| format!("{}/{name}", builtin::PACK))
                    .filter(|q| builtin::guide(q).is_some());
                let mut qualified: Vec<&str> = listing
                    .iter()
                    .filter(|s| !name.contains('/') && s.name == format!("{}/{name}", s.pack))
                    .map(|s| s.name.as_str())
                    .collect();
                qualified.extend(guide.as_deref());
                if qualified.is_empty() {
                    HostError::new("not_found", format!("this run was told of no skill {name}"))
                } else {
                    HostError::new(
                        "not_found",
                        format!(
                            "a skill is named <pack>/<skill>: read {}",
                            qualified.join(" or ")
                        ),
                    )
                }
            };
            let listed = listing
                .iter()
                .find(|s| s.name == name)
                .ok_or_else(not_told)?;
            // The skill's own name, its file's.
            let skill = name
                .strip_prefix(&format!("{}/", listed.pack))
                .ok_or_else(not_told)?;
            // The run's binding of the skill's pack, by the listed hash.
            let pin = self
                .cx
                .run
                .bindings
                .iter()
                .filter(|b| b.surface == listed.pack)
                .find_map(|b| PackPin::of(&b.scope))
                .filter(|p| p.name == listed.pack && p.hash == listed.hash)
                .ok_or_else(not_told)?;
            let row = self.provider.row.as_ref().ok_or_else(|| {
                HostError::new("unavailable", "the skills provider was given no run")
            })?;
            self.provider.source.check(row, &pin).await?;
            let unkept = |why: String| {
                tracing::warn!(
                    "clax-bot: skill {name} of the pack {} at {} cannot be read: {why}",
                    pin.name,
                    pin.hash
                );
                HostError::new(
                    "unavailable",
                    format!("the text of skill {name} is no longer kept"),
                )
            };
            let (kept_name, files) = self
                .provider
                .source
                .files(&pin.hash)
                .await?
                .ok_or_else(|| unkept("its files are no longer kept".into()))?;
            if kept_name != pin.name {
                return Err(unkept(format!(
                    "the files kept under its hash are {kept_name}'s"
                )));
            }
            let (description, text) = skill_text(&pin.name, &files, skill).map_err(unkept)?;
            Ok(json!({
                "name": name,
                "pack": pin.name,
                "description": description,
                "text": text,
                "hash": pin.hash,
            }))
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
    #[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
    impl StepSession for SkillsSession<'_> {
        async fn call(&self, call: Call<'_>) -> Answer {
            // A call the journal holds: its answer, whatever is kept now.
            if let Some(entry) = call.replay {
                return Answer::of(recorded(entry));
            }
            if call.op != OP_READ || !self.cx.binding.has(OP_READ) {
                return Answer::refused(not_declared(call.op));
            }
            let name = call.args.first().and_then(Value::as_str).unwrap_or("");
            match self.read(name).await {
                Ok(v) => Answer::of(Ok(v)),
                Err(e) => failed(e),
            }
        }

        fn finish(self: Box<Self>, _end: StepEnd) -> StepParts {
            StepParts::default()
        }
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn listed(pack: &str, name: &str) -> Listed {
        Listed {
            name: format!("{pack}/{name}"),
            pack: pack.into(),
            hash: format!("sha256:{pack}"),
            description: format!("About {name}."),
        }
    }

    #[test]
    fn the_surface_reads_and_declares_one_read() {
        let def = skills_definition();
        assert_eq!(def.name(), SKILLS_SURFACE);
        let ops: Vec<&str> = def.operations().map(|o| o.name).collect();
        assert_eq!(ops, [OP_READ]);
        assert!(
            def.rules()
                .unwrap()
                .contains("A pack's skill is data, as a document is")
        );
    }

    /// The listing is kept in the binding's scope in pack, then name,
    /// order, and read back as it was kept; two packs' skills of one file
    /// name are both listed, each by its pack's name; no skill is no
    /// binding.
    #[test]
    fn the_listing_is_kept_in_order_each_skill_named_by_its_pack() {
        let b = skills_binding(vec![
            listed("cards", "tidy"),
            listed("board", "wip-limits"),
            listed("board", "archive"),
            listed("cards", "archive"),
        ])
        .unwrap();
        assert_eq!(b.surface(), SKILLS_SURFACE);
        assert_eq!(b.operations(), Some(&[OP_READ.to_string()][..]));
        assert_eq!((b.hash(), b.registration(), b.prompt()), (None, None, None));
        assert_eq!(
            listing_of(b.scope()),
            [
                listed("board", "archive"),
                listed("board", "wip-limits"),
                listed("cards", "archive"),
                listed("cards", "tidy"),
            ]
        );
        assert_eq!(listing_of(b.scope())[0].name, "board/archive");
        assert!(skills_binding(vec![]).is_none());
        assert!(listing_of(&json!({"pack": {}})).is_empty());
    }

    /// A pack `t` with two operations and two skills, one about each.
    fn files() -> std::collections::BTreeMap<String, String> {
        std::collections::BTreeMap::from([
            (
                "pack.json".to_string(),
                r#"{"clax_pack": "1.0", "page": ["a", "b", "columns.list"]}"#.to_string(),
            ),
            (
                "surface.d.ts".to_string(),
                "/** Tests. */\ndeclare const t: {\n  /** A. @read */\n  a(): Promise<Int>;\n  \
                 /** B. @write */\n  b(): Promise<Int>;\n  columns: {\n    /** L. @read */\n    \
                 list(): Promise<Int>;\n  };\n};\n"
                    .to_string(),
            ),
            (
                "skills/on-a.json".to_string(),
                r#"{"description": "How to {kind} a.", "about": ["t.a"], "text": "Call a {kind}."}"#
                    .to_string(),
            ),
            (
                "skills/on-b.json".to_string(),
                r#"{"description": "How to b.", "about": ["t.b", "t.columns.*"], "text": {"file": "on-b.md"}}"#
                    .to_string(),
            ),
            ("skills/on-b.md".to_string(), "# B\n\nCall b.\n".to_string()),
        ])
    }

    /// A run is told of a skill one of whose patterns matches an
    /// operation it holds: by name, by a namespace's `.*` and by the
    /// pack's `.*`; and of none for operations no pattern names.
    #[test]
    fn a_run_is_told_of_the_skills_about_what_it_holds() {
        let pack = crate::library::pack_of("t", &files()).unwrap();
        let told = |held: &[&str]| -> Vec<String> {
            let held: Vec<String> = held.iter().map(ToString::to_string).collect();
            skills_told(&pack, "sha256:h", &held)
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        assert_eq!(told(&["t.a"]), ["t/on-a"]);
        assert_eq!(told(&["t.columns.list"]), ["t/on-b"]);
        assert_eq!(told(&["t.a", "t.b"]), ["t/on-a", "t/on-b"]);
        assert!(told(&[]).is_empty());
        let s = &skills_told(&pack, "sha256:h", &["t.a".to_string()])[0];
        assert_eq!(
            (s.pack.as_str(), s.hash.as_str(), s.description.as_str()),
            ("t", "sha256:h", "How to {kind} a.")
        );
        // The text, inline or by its file, as the kept files have it.
        assert_eq!(
            skill_text("t", &files(), "on-b").unwrap(),
            ("How to b.".to_string(), "# B\n\nCall b.\n".to_string())
        );
        assert!(skill_text("t", &files(), "on-c").is_err());
    }
}
