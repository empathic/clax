//! Clax's own guides: skills of the reserved pack name `clax`
//! (`clax/db`, `clax/packs`, `clax/sample`), whose texts are files beside this one
//! (`src/skills/clax/<guide>.md`), built into the program, so that the
//! daemon and the Worker serve the same bytes. A run of Clax's own kind
//! reads one with `clax.skills.read("clax/<guide>")`, as it reads a
//! pack's skill; no pack can take the name `clax`
//! (`clax_surface::Reserved` holds it, and `clax_pack::check` refuses
//! such a pack `reserved_name`). The prompt's section on what a page can
//! do names them, and a run records each one's hash among its prompt
//! pieces (`skill:clax/<guide>`, `crate::prompt::system_pieces_at`), the
//! hash its read answers ([`hash`]).

/// The pack name Clax's own guides are named under.
pub const PACK: &str = "clax";

/// One of Clax's guides: its name below [`PACK`], its description, and
/// its text.
#[derive(Clone, Copy, Debug)]
pub struct Guide {
    pub name: &'static str,
    pub description: &'static str,
    pub text: &'static str,
}

/// Clax's guides, in name order.
pub const GUIDES: &[Guide] = &[
    Guide {
        name: "db",
        description: "How a page keeps documents (`db`): the calls, who may read and write where, and the limits.",
        text: include_str!("clax/db.md"),
    },
    Guide {
        name: "packs",
        description: "The way to put a model in a page: a clax's own agent, with tools over its documents. A pack's files, a complete example, how the page starts it, and what is refused.",
        text: include_str!("clax/packs.md"),
    },
    Guide {
        name: "sample",
        description: "How a page asks a model one question directly (`sample`), the few cases to choose it over a pack's agent, and where it is served.",
        text: include_str!("clax/sample.md"),
    },
];

/// The guide named `name` (`clax/<guide>`).
#[must_use]
pub fn guide(name: &str) -> Option<&'static Guide> {
    let guide = name.strip_prefix(PACK)?.strip_prefix('/')?;
    GUIDES.iter().find(|g| g.name == guide)
}

/// The hash a guide is read by: `sha256:` and the SHA-256 of its text,
/// as a pack's hash is written.
#[must_use]
pub fn hash(guide: &Guide) -> String {
    format!(
        "sha256:{}",
        clax_core::audit::sha256_hex(guide.text.as_bytes())
    )
}

/// The files of a guide's complete example (`clax/packs` has one): each
/// fenced block under a `#### `<path>`` heading, by its path from the
/// clax's root, as the clax would publish it. A heading with no block
/// after it is no file.
#[must_use]
pub fn example(text: &str) -> std::collections::BTreeMap<String, String> {
    let mut files = std::collections::BTreeMap::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(path) = line
            .strip_prefix("#### `")
            .and_then(|rest| rest.strip_suffix('`'))
        else {
            continue;
        };
        if lines.find(|l| l.starts_with("```")).is_none() {
            break;
        }
        let mut body = String::new();
        for l in lines.by_ref() {
            if l == "```" {
                break;
            }
            body.push_str(l);
            body.push('\n');
        }
        files.insert(path.to_string(), body);
    }
    files
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn guides_are_found_by_their_qualified_name_alone() {
        assert_eq!(guide("clax/packs").unwrap().name, "packs");
        assert_eq!(guide("clax/sample").unwrap().name, "sample");
        assert!(guide("packs").is_none());
        assert!(guide("clax/").is_none());
        assert!(guide("claxx/packs").is_none());
        assert!(guide("board/packs").is_none());
        let names: Vec<&str> = GUIDES.iter().map(|g| g.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        let h = hash(guide("clax/packs").unwrap());
        assert!(h.starts_with("sha256:") && h.len() == 7 + 64, "{h}");
    }

    const SAMPLE_DTS: &str = include_str!("../../../../web/contract/0.3.0/sample.d.ts");
    const DB_DTS: &str = include_str!("../../../../web/contract/0.3.0/db.d.ts");
    const CONTRACT: &str = include_str!("../../../../docs/contract.md");

    fn text(name: &str) -> &'static str {
        guide(&format!("{PACK}/{name}")).unwrap().text
    }

    /// What `clax/sample` says is so: its figures are the code's, every
    /// name of the API and error code it uses is the contract's, and
    /// where it works is what the contract says. (That the hosted Worker
    /// serves no `sample` is `crates/clax-worker/src/instance.rs`,
    /// `Sampler::disabled()`, which this crate cannot reach.)
    #[test]
    fn the_sample_guides_claims_are_the_codes_and_the_contracts() {
        let t = text("sample");
        assert!((clax_core::config::DAILY_COST_CAP_USD - 0.5).abs() < f64::EPSILON);
        assert!(t.contains("$0.50 a day by default") && t.contains("`daily_cost_cap_usd`"));
        assert_eq!(clax_sample::request::MAX_PROMPT_BYTES, 64 * 1024);
        assert!(t.contains("at most 64 KiB of text"));
        for name in [
            "sample.json",
            "onText",
            "signal",
            "modelTier",
            "\"quick\"",
            "cache: false",
            "not_granted",
            "rate_limited",
            "refused",
            "invalid_json",
            "upstream_error",
        ] {
            assert!(SAMPLE_DTS.contains(name), "sample.d.ts names no {name}");
        }
        for code in ["not_granted", "rate_limited", "refused", "invalid_json"] {
            assert!(t.contains(&format!("`{code}`")), "{code}");
        }
        assert!(CONTRACT.contains(
            "`sample`: `sample(input, options)`, `sample.json`, and `sample.limits` ask\n  Claude with the API key configured on the person's machine, and only in\n  the person's own browser"
        ));
        assert!(CONTRACT.contains("Each app may spend up to `daily_cost_cap_usd` a day"));
    }

    /// What `clax/db` says is so: its limits are the store's, its rules
    /// example is a declaration a publish takes, a broken one is refused
    /// with the code it names, and every call it names is the contract's.
    #[test]
    fn the_db_guides_claims_are_the_codes_and_the_contracts() {
        let t = text("db");
        assert_eq!(clax_store::docs::MAX_DOCS, 5000);
        assert!(t.contains("At most 5000 documents per artifact."));
        assert_eq!(clax_core::db::MAX_DOC_BYTES, 256 * 1024);
        assert_eq!(clax_core::db::MAX_DOC_DEPTH, 32);
        assert!(t.contains("at most 32 levels deep and 256 KiB"));
        // The guide's declaration, as it is written there.
        let at = t
            .find("{\"capabilities\": {\"db\": {\"rules\"")
            .expect("the rules");
        let end = at + t[at..].find("\n```").expect("its block's end");
        let declared: serde_json::Value = serde_json::from_str(&t[at..end]).unwrap();
        clax_core::capabilities::validate(&declared["capabilities"]).unwrap();
        let broken = serde_json::json!({"db": {"rules": [{"path": "", "read": "nobody"}]}});
        let refused = clax_core::capabilities::validate(&broken).unwrap_err();
        assert!(
            format!("{refused:?}").contains("invalid_capabilities"),
            "{refused:?}"
        );
        for call in [
            "collection(path: string)",
            "doc(path: string)",
            "add(data:",
            "where(field: string",
            "orderBy(field: string",
            "limit(n: number)",
            "onSnapshot(",
            "set(data:",
            "update(data:",
            "delete()",
        ] {
            assert!(DB_DTS.contains(call), "db.d.ts declares no {call}");
        }
        for level in ["`public`", "`view`", "`interact`", "`admin`", "`owner`"] {
            assert!(DB_DTS.contains(level), "{level}");
        }
    }

    /// The refusal codes `clax/packs` names are the Pack API's, and the
    /// codes it says `draft.publish` answers are the operation's.
    #[test]
    fn the_packs_guides_codes_are_the_checks_and_the_operations() {
        let t = text("packs");
        let codes: Vec<&str> = clax_pack::Code::ALL.iter().map(|c| c.as_str()).collect();
        for code in [
            "invalid_name",
            "library_module",
            "missing_export",
            "unexpected_file",
        ] {
            assert!(codes.contains(&code), "{code}");
            assert!(t.contains(&format!("`{code}`")), "{code}");
        }
        let publish = crate::api::definition()
            .operation("draft.publish")
            .expect("draft.publish");
        for code in ["invalid", "tests_failed", "tests_inconclusive"] {
            assert!(publish.op.throws.iter().any(|c| c == code), "{code}");
            assert!(t.contains(&format!("`{code}`")), "{code}");
        }
    }

    fn example_files(text: &str) -> std::collections::BTreeMap<String, Vec<u8>> {
        super::example(text)
            .into_iter()
            .map(|(path, body)| (path, body.into_bytes()))
            .collect()
    }

    /// The guide's complete pack passes Clax's checks, as a publish runs
    /// them against Clax's own surface's reserved names, and every one
    /// of its cases passes through the library runtime: the example a
    /// model is told to start from would publish.
    #[tokio::test]
    async fn the_packs_guides_example_passes_its_checks_and_its_cases() {
        let files = example_files(guide("clax/packs").unwrap().text);
        assert!(files.contains_key("clax.json"), "{:?}", files.keys());
        assert!(files.contains_key("packs/bar/lib.js"), "{:?}", files.keys());
        let reserved = clax_surface::Reserved::of(&[crate::api::definition()]);
        let report = clax_pack::check(&files, &clax_pack::Settings::default(), &reserved);
        assert!(report.ok(), "{:#?}", report.refusals);
        let [pack] = report.valid.as_slice() else {
            panic!("one valid pack: {:?}", report.packs)
        };
        assert_eq!(pack.name, "bar");
        assert!(pack.agents.contains_key("bartender"));
        let sandbox = clax_bot_js::QuickJs::new(Vec::<String>::new());
        let ran = clax_pack_run::run_cases(&sandbox, pack, &report.valid, &[]).await;
        let names: Vec<&str> = ran.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(names, ["add-existing", "add-new", "menu"]);
        for (name, verdict, observed) in &ran {
            assert_eq!(
                verdict.status,
                clax_pack::Status::Passed,
                "{name}: {verdict:#?} {observed:#?}"
            );
        }
    }
}
