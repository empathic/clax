//! The page runtime's contract versions: the root contract a page declares
//! in `clax.json` (`"contract": "clax@1.0"`) and the version each capability
//! declares in its config (`"version": "1.2"`), against the versions this
//! daemon serves (`web/contract/versions.json`, the type definitions under
//! `web/contract/<name>/<major>.<minor>/`).
//!
//! `<major>.<minor>` means "written against this major, needing at least
//! this minor": minors only add, a major may break. The daemon serves the
//! latest minor of each major it supports, so a declaration is satisfied
//! when its major is served at a minor at least the one asked.

use crate::{CoreError, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

/// The root contract's name: a manifest's `contract` is `clax@<version>`.
pub const ROOT: &str = "clax";

/// A contract version, `<major>.<minor>`, each a decimal number with no
/// leading zero (`1.0`, `2.13`; never `01.0`, `1`, or `v1.0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl Version {
    /// `1.0`: every capability's first version, and the version of a
    /// capability that declares none.
    pub const FIRST: Version = Version { major: 1, minor: 0 };

    /// The legacy root, [`LEGACY_ROOT`]: the claude.ai contract as Clax
    /// extended it (`web/contract/0.3.0/`), which the page runtime serves
    /// as a mapping over the latest `clax@` one (`window.claude` beside
    /// `window.clax`).
    pub const LEGACY: Version = Version { major: 0, minor: 3 };
}

/// The wire form of the legacy root ([`Version::LEGACY`]): what a
/// `clax.json` or a `contract` argument names to be served `window.claude`.
/// A version that names no contract at all (every one published before
/// root contracts) is served the same.
pub const LEGACY_ROOT: &str = "claude@0.3";

/// A version that is not `<major>.<minor>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadVersion;

impl fmt::Display for BadVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a version is \"<major>.<minor>\", such as \"1.0\"")
    }
}

impl std::error::Error for BadVersion {}

/// One number of a version: decimal digits, no leading zero, within `u32`.
fn number(s: &str) -> std::result::Result<u32, BadVersion> {
    let canonical =
        !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if !canonical {
        return Err(BadVersion);
    }
    s.parse().map_err(|_| BadVersion)
}

impl FromStr for Version {
    type Err = BadVersion;

    fn from_str(s: &str) -> std::result::Result<Self, BadVersion> {
        let (major, minor) = s.split_once('.').ok_or(BadVersion)?;
        Ok(Version {
            major: number(major)?,
            minor: number(minor)?,
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The root contract a wire value names: `clax@1.0` is `Some(1.0)` and
/// [`LEGACY_ROOT`] is `Some(Version::LEGACY)`; anything else (a legacy
/// stored value such as `0.3.0`, a malformed one, `clax@0.3`) is `None`.
#[must_use]
pub fn parse_root(s: &str) -> Option<Version> {
    if s == LEGACY_ROOT {
        return Some(Version::LEGACY);
    }
    s.strip_prefix(ROOT)?
        .strip_prefix('@')?
        .parse()
        .ok()
        .filter(|v| *v != Version::LEGACY)
}

/// The wire form of root contract `v`: `clax@<v>`, or [`LEGACY_ROOT`].
#[must_use]
pub fn root_wire(v: Version) -> String {
    if v == Version::LEGACY {
        LEGACY_ROOT.to_string()
    } else {
        format!("{ROOT}@{v}")
    }
}

/// `root` when it is a `clax@` root: `None` for the legacy one, named
/// ([`Version::LEGACY`]) or not.
#[must_use]
pub fn clax_root(root: Option<Version>) -> Option<Version> {
    root.filter(|v| *v != Version::LEGACY)
}

/// The root a write that declares none, to an artifact with no version to
/// carry one from, is given: the legacy one when its page text calls the
/// legacy runtime ([`legacy_calls_in`]), else `clax@1.0`, the root of a
/// writer that knows of none.
#[must_use]
pub fn infer(files: &std::collections::BTreeMap<String, crate::publish::FileChange>) -> Version {
    if legacy_calls_in(files).is_empty() {
        Version::FIRST
    } else {
        Version::LEGACY
    }
}

/// What a publish answers when its version's root was not declared but
/// worked out, `root`: which one, why, and how to choose another.
#[must_use]
pub fn inferred_notice(root: Version) -> String {
    if root == Version::LEGACY {
        format!(
            "no contract was declared, so this version is served under \"{LEGACY_ROOT}\" (written into clax.json): window.claude, as a mapping over window.clax. To move the page to \"{}\", pass contract; {PORT_LEGACY}",
            root_wire(Version::FIRST)
        )
    } else {
        format!(
            "no contract was declared, so this version is served under \"{}\" (written into clax.json); pass contract, or name it in clax.json, to choose",
            root_wire(root)
        )
    }
}

/// Whether a write declaring root `declared` changes the root an artifact
/// stores, `stored` (its `contract_version`: `clax@<major>.<minor>`, or a
/// legacy value such as `0.3.0`), in the sense `admin_only` gates: a move
/// from one `clax@` root to another, a minor included, or from a `clax@`
/// root to the legacy one ([`LEGACY_ROOT`]). That is a change of
/// the declaration, which the artifact's administrator alone makes, as for
/// its capabilities. `None` declares no root (the previous version's is
/// carried, or a restore brings a legacy version back): no change. A
/// legacy artifact's first `clax@` root is no change either: it is an
/// editor's to name.
#[must_use]
pub fn changes_root(declared: Option<Version>, stored: &str) -> bool {
    match (declared, parse_root(stored)) {
        (Some(d), Some(s)) => d != s,
        _ => false,
    }
}

/// The bridge tag's `data-contract` for a version whose `clax.json`
/// declares root `root` ([`crate::manifest::root_of`]), and what an
/// artifact stores as the root of such a version: `clax@<root>`, or
/// [`crate::model::LEGACY_CONTRACT`] for a version of the legacy root,
/// named ([`LEGACY_ROOT`]) or not (no `clax.json`, or one naming no
/// `contract`: every version published before root contracts among
/// them). Each version is served under its own root, whatever the
/// artifact's stored one is now.
#[must_use]
pub fn stamp(root: Option<Version>) -> String {
    clax_root(root).map_or_else(|| crate::model::LEGACY_CONTRACT.to_string(), root_wire)
}

/// The capability a declared name's versions are those of: `self` is the
/// `artifact` capability's other name.
fn canonical(name: &str) -> &str {
    match name {
        "self" => "artifact",
        other => other,
    }
}

/// The contract versions a daemon serves: for the root ([`ROOT`]) and each
/// capability, the latest minor of each major it supports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    versions: BTreeMap<String, Vec<Version>>,
}

impl Served {
    /// What this build serves: `web/contract/versions.json`.
    ///
    /// # Panics
    /// When that file is not a valid listing (a unit test pins it).
    pub fn get() -> &'static Served {
        static SERVED: OnceLock<Served> = OnceLock::new();
        SERVED.get_or_init(|| {
            Served::from_json(include_str!("../../../web/contract/versions.json"))
                .expect("web/contract/versions.json lists versions")
        })
    }

    /// A listing in `versions.json`'s shape: an object of names, each an
    /// array of `<major>.<minor>` strings, at most one per major.
    ///
    /// # Errors
    /// `invalid_args` naming the first problem.
    pub fn from_json(text: &str) -> Result<Served> {
        let bad = |m: String| CoreError::invalid("invalid_args", m);
        let raw: BTreeMap<String, Vec<String>> = serde_json::from_str(text)
            .map_err(|e| bad(format!("a contract listing maps names to versions: {e}")))?;
        let mut versions = BTreeMap::new();
        for (name, list) in raw {
            let mut vs: Vec<Version> = Vec::with_capacity(list.len());
            for v in &list {
                let v: Version = v
                    .parse()
                    .map_err(|_| bad(format!("{name}: '{v}' is not <major>.<minor>")))?;
                if vs.iter().any(|w| w.major == v.major) {
                    return Err(bad(format!("{name}: major {} is listed twice", v.major)));
                }
                vs.push(v);
            }
            vs.sort();
            versions.insert(name, vs);
        }
        Ok(Served { versions })
    }

    /// The served version satisfying `want` for `name`: the served minor of
    /// `want.major`, when it is at least `want.minor`. `None` when `name`
    /// is not served at that major, or only at a lower minor.
    #[must_use]
    pub fn satisfies(&self, name: &str, want: Version) -> Option<Version> {
        self.versions
            .get(canonical(name))?
            .iter()
            .find(|v| v.major == want.major && v.minor >= want.minor)
            .copied()
    }

    /// The latest root contract served: the one the daemon declares for
    /// the versions it writes of its own (a ClaxBot brief's placeholder, an
    /// external artifact's link page).
    ///
    /// # Panics
    /// When the listing serves no root (a unit test pins this build's).
    #[must_use]
    pub fn latest_root(&self) -> Version {
        *self
            .versions
            .get(ROOT)
            .and_then(|vs| vs.last())
            .expect("a daemon serves a root contract")
    }

    /// The versions `name` is served at, for a refusal's message: `1.0,
    /// 2.3`, or `none`.
    fn listed(&self, name: &str) -> String {
        match self.versions.get(canonical(name)) {
            Some(vs) if !vs.is_empty() => vs
                .iter()
                .map(Version::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            _ => "none".to_string(),
        }
    }
}

/// `contract_unsupported`: `asked` (`contract clax@2.0`, `capability db
/// 3.1`) is not served, and `name` is served at what [`Served`] lists.
fn unsupported(asked: &str, served: &Served, name: &str) -> CoreError {
    CoreError::invalid(
        "contract_unsupported",
        format!(
            "{asked} is not served here; this Clax serves {name} at {}",
            served.listed(name)
        ),
    )
}

/// How a page written for the legacy runtime moves to `clax@1.0`, which
/// serves no `window.claude`: the words of a publish's warning
/// ([`legacy_warning`]) and of its notice of a root worked out for it
/// ([`inferred_notice`]).
pub const PORT_LEGACY: &str = "clax@1.0 serves no window.claude, so port the page's calls to window.clax: `await window.claude.use(\"x\")` becomes `window.clax.x` once `await clax.x.available` is true, and `claude.assetUrl(id)` becomes `clax.assetUrl(id)`";

/// Whether `line` calls the legacy runtime: `window.claude`,
/// `claude.use(` or `claude.assetUrl`.
fn calls_legacy(line: &str) -> bool {
    line.contains("window.claude")
        || line.contains("claude.use(")
        || line.contains("claude.assetUrl")
}

/// Each `path:line` (1-based) of `text`, the file at `path`, that calls
/// the legacy runtime (`window.claude`, `claude.use(`, `claude.assetUrl`),
/// which a version under a `clax@` root is not served.
#[must_use]
pub fn legacy_calls(path: &str, text: &str) -> Vec<String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| calls_legacy(line))
        .map(|(i, _)| format!("{path}:{}", i + 1))
        .collect()
}

/// Whether a file of `content_type` is text a page's scripts run from:
/// HTML, JavaScript or SVG, the files [`legacy_calls`] reads.
#[must_use]
pub fn page_text(content_type: &str) -> bool {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    ct == "text/html" || ct == "image/svg+xml" || ct.ends_with("javascript")
}

/// [`legacy_calls`] of each page-text file ([`page_text`]) `files` puts,
/// in path order.
#[must_use]
pub fn legacy_calls_in(
    files: &std::collections::BTreeMap<String, crate::publish::FileChange>,
) -> Vec<String> {
    files
        .iter()
        .filter_map(|(path, change)| match change {
            crate::publish::FileChange::Put(f) if page_text(&f.content_type) => {
                std::str::from_utf8(&f.bytes)
                    .ok()
                    .map(|t| legacy_calls(path, t))
            }
            _ => None,
        })
        .flatten()
        .collect()
}

/// At most this many places are named in [`legacy_warning`].
const SHOWN_CALLS: usize = 12;

/// The warning a publish answers when the version it made, under a `clax@`
/// root, has files that call the legacy runtime at `calls`
/// ([`legacy_calls`]); `None` when there are none.
#[must_use]
pub fn legacy_warning(calls: &[String]) -> Option<String> {
    if calls.is_empty() {
        return None;
    }
    let shown = calls
        .iter()
        .take(SHOWN_CALLS)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let more = match calls.len().saturating_sub(SHOWN_CALLS) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    Some(format!(
        "these lines call window.claude, which this version is not served: {shown}{more}; {PORT_LEGACY}"
    ))
}

/// Checks a declaration against what `served` serves: the root contract
/// `root` (the one in force: declared, else the previous version's),
/// and each capability of `caps` that declares a `version` (already
/// validated, [`crate::capabilities::validate`]). A capability without a
/// `version` is at `1.0` and is not checked here.
///
/// # Errors
/// `contract_unsupported` naming the root or the capability, the version
/// asked and the versions served; `invalid_manifest` when a capability
/// declares a `version` with no `clax@` root in force (capability
/// versions belong to the root contract `clax@1.0` and later; the legacy
/// root, which is always served, has none).
pub fn check(root: Option<Version>, caps: &Value, served: &Served) -> Result<()> {
    let root = clax_root(root);
    if let Some(v) = root
        && served.satisfies(ROOT, v).is_none()
    {
        return Err(unsupported(
            &format!("contract {}", root_wire(v)),
            served,
            ROOT,
        ));
    }
    for (name, cfg) in caps.as_object().into_iter().flatten() {
        let Some(want) = cfg.get("version") else {
            continue;
        };
        let Some(want) = want.as_str().and_then(|w| w.parse::<Version>().ok()) else {
            continue;
        };
        if root.is_none() {
            return Err(CoreError::invalid(
                "invalid_manifest",
                format!(
                    "capabilities.{name}.version needs a clax@ root contract: declare \"contract\": \"{}\" in clax.json, or pass contract",
                    root_wire(Version::FIRST)
                ),
            ));
        }
        if served.satisfies(name, want).is_none() {
            return Err(unsupported(
                &format!("capability {name} {want}"),
                served,
                name,
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(s: &str) -> Version {
        s.parse().unwrap()
    }

    fn code(r: Result<()>) -> Option<&'static str> {
        match r {
            Ok(()) => None,
            Err(CoreError::Invalid { code, .. }) => Some(code),
            Err(e) => panic!("{e:?}"),
        }
    }

    #[test]
    fn a_version_is_two_canonical_numbers() {
        assert_eq!(v("1.0"), Version { major: 1, minor: 0 });
        assert_eq!(v("0.0"), Version { major: 0, minor: 0 });
        assert_eq!(
            v("12.304"),
            Version {
                major: 12,
                minor: 304
            }
        );
        assert_eq!(v("2.13").to_string(), "2.13");
        for bad in [
            "",
            "1",
            "1.",
            ".1",
            "01.0",
            "1.00",
            "v1.0",
            "1.0.0",
            "1.-1",
            "+1.0",
            " 1.0",
            "1.0 ",
            "4294967296.0",
            "1,0",
        ] {
            assert_eq!(bad.parse::<Version>(), Err(BadVersion), "{bad:?}");
        }
        assert!(v("1.2") < v("1.10"));
        assert!(v("1.10") < v("2.0"));
    }

    #[test]
    fn the_root_wire_form_is_clax_at_a_version() {
        assert_eq!(parse_root("clax@1.0"), Some(Version::FIRST));
        assert_eq!(root_wire(v("2.3")), "clax@2.3");
        for legacy in [
            "0.3.0",
            "0.2.61",
            "1",
            "",
            "clax@1",
            "clax@01.0",
            "claude@0.2.61",
            "clax1.0",
        ] {
            assert_eq!(parse_root(legacy), None, "{legacy:?}");
        }
        assert_eq!(stamp(Some(Version::FIRST)), "clax@1.0");
        assert_eq!(stamp(None), "0.3.0");
    }

    #[test]
    fn only_a_move_between_clax_roots_changes_the_root() {
        assert!(!changes_root(None, "clax@1.0"));
        assert!(!changes_root(None, "0.3.0"));
        assert!(!changes_root(Some(v("1.0")), "clax@1.0"));
        // A legacy artifact's first clax@ root, from any legacy value.
        for legacy in ["0.3.0", "0.2.61", ""] {
            assert!(!changes_root(Some(v("1.0")), legacy), "{legacy:?}");
            assert!(!changes_root(Some(v("2.0")), legacy), "{legacy:?}");
        }
        // Between clax@ roots, a minor included, either way.
        assert!(changes_root(Some(v("1.1")), "clax@1.0"));
        assert!(changes_root(Some(v("2.0")), "clax@1.0"));
        assert!(changes_root(Some(v("1.0")), "clax@1.1"));
        assert!(changes_root(Some(v("1.0")), "clax@2.0"));
    }

    #[test]
    fn this_build_serves_root_1_1_and_every_capability_at_1_0() {
        let s = Served::get();
        assert_eq!(s.latest_root(), v("1.1"));
        // A page written against root 1.0 is served 1.1: minors only add.
        assert_eq!(s.satisfies("clax", Version::FIRST), Some(v("1.1")));
        assert_eq!(s.satisfies("clax", v("1.1")), Some(v("1.1")));
        assert_eq!(s.satisfies("clax", v("1.2")), None);
        for name in ["db", "room", "net", "artifact", "self"] {
            assert_eq!(
                s.satisfies(name, Version::FIRST),
                Some(Version::FIRST),
                "{name}"
            );
        }
    }

    #[test]
    fn satisfies_takes_the_served_minor_of_the_major_asked() {
        let s = Served::from_json(r#"{"clax": ["1.0"], "db": ["1.3", "2.0"]}"#).unwrap();
        assert_eq!(s.satisfies("db", v("1.0")), Some(v("1.3")));
        assert_eq!(s.satisfies("db", v("1.3")), Some(v("1.3")));
        assert_eq!(s.satisfies("db", v("1.4")), None);
        assert_eq!(s.satisfies("db", v("2.0")), Some(v("2.0")));
        assert_eq!(s.satisfies("db", v("3.0")), None);
        assert_eq!(s.satisfies("room", v("1.0")), None);
        for bad in [
            r#"{"db": ["1.0", "1.2"]}"#,
            r#"{"db": ["1"]}"#,
            r#"{"db": "1.0"}"#,
            "[]",
        ] {
            assert!(Served::from_json(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn check_refuses_what_is_not_served() {
        let s = Served::from_json(r#"{"clax": ["1.0"], "db": ["1.0"], "room": ["1.0"]}"#).unwrap();
        let one = Some(Version::FIRST);
        assert_eq!(code(check(None, &json!({}), &s)), None);
        assert_eq!(code(check(None, &json!({"db": {}}), &s)), None);
        assert_eq!(
            code(check(
                one,
                &json!({"db": {"version": "1.0"}, "room": {}}),
                &s
            )),
            None
        );
        assert_eq!(
            code(check(Some(v("2.0")), &json!({}), &s)),
            Some("contract_unsupported")
        );
        assert_eq!(
            code(check(Some(v("1.1")), &json!({}), &s)),
            Some("contract_unsupported")
        );
        assert_eq!(
            code(check(one, &json!({"db": {"version": "2.0"}}), &s)),
            Some("contract_unsupported")
        );
        assert_eq!(
            code(check(one, &json!({"db": {"version": "1.1"}}), &s)),
            Some("contract_unsupported")
        );
        assert_eq!(
            code(check(one, &json!({"account": {"version": "1.0"}}), &s)),
            Some("contract_unsupported")
        );
        assert_eq!(
            code(check(None, &json!({"db": {"version": "1.0"}}), &s)),
            Some("invalid_manifest")
        );
    }

    #[test]
    fn the_latest_root_is_the_highest_served() {
        let s = Served::from_json(r#"{"clax": ["2.1", "1.4"]}"#).unwrap();
        assert_eq!(s.latest_root(), v("2.1"));
    }

    #[test]
    fn the_legacy_root_has_a_name_and_is_served_as_unnamed_legacy_versions_are() {
        assert_eq!(parse_root("claude@0.3"), Some(Version::LEGACY));
        assert_eq!(root_wire(Version::LEGACY), "claude@0.3");
        assert_eq!(parse_root("clax@0.3"), None);
        assert_eq!(stamp(Some(Version::LEGACY)), "0.3.0");
        assert_eq!(clax_root(Some(Version::LEGACY)), None);
        assert_eq!(clax_root(Some(Version::FIRST)), Some(Version::FIRST));
        // Always served, with no capability versions; naming it on a
        // `clax@` page is a change of the root.
        let s = Served::from_json(r#"{"clax": ["1.0"], "db": ["1.0"]}"#).unwrap();
        assert_eq!(
            code(check(Some(Version::LEGACY), &json!({"db": {}}), &s)),
            None
        );
        assert_eq!(
            code(check(
                Some(Version::LEGACY),
                &json!({"db": {"version": "1.0"}}),
                &s
            )),
            Some("invalid_manifest")
        );
        assert!(changes_root(Some(Version::LEGACY), "clax@1.0"));
        assert!(!changes_root(Some(Version::LEGACY), "0.3.0"));
    }

    #[test]
    fn an_undeclared_root_is_worked_out_from_the_pages_calls() {
        use crate::publish::{DecodedFile, FileChange};
        let page = |html: &str| {
            std::collections::BTreeMap::from([(
                "index.html".to_string(),
                FileChange::Put(DecodedFile {
                    bytes: html.as_bytes().to_vec(),
                    content_type: "text/html".into(),
                }),
            )])
        };
        assert_eq!(
            infer(&page("<script>clax.db.available</script>")),
            Version::FIRST
        );
        assert_eq!(
            infer(&page("<script>await window.claude.use(\"db\")</script>")),
            Version::LEGACY
        );
        let n = inferred_notice(Version::FIRST);
        assert!(n.contains("served under \"clax@1.0\""), "{n}");
        let n = inferred_notice(Version::LEGACY);
        assert!(n.contains("served under \"claude@0.3\""), "{n}");
        assert!(
            n.contains("`claude.assetUrl(id)` becomes `clax.assetUrl(id)`"),
            "{n}"
        );
    }

    #[test]
    fn legacy_calls_name_each_line_that_calls_the_legacy_runtime() {
        let text = "<script>\nconst db = await window.claude.use(\"db\");\nclax.db.available;\nimg.src = claude.assetUrl(id);\nconst x = claude.use(\"room\");\n</script>";
        assert_eq!(
            legacy_calls("index.html", text),
            ["index.html:2", "index.html:4", "index.html:5"]
        );
        assert!(legacy_calls("index.html", "window.clax.db; clax.assetUrl(id)").is_empty());
        assert_eq!(legacy_warning(&[]), None);
        let many: Vec<String> = (1..=14).map(|n| format!("a.js:{n}")).collect();
        let w = legacy_warning(&many).unwrap();
        assert!(
            w.starts_with(
                "these lines call window.claude, which this version is not served: a.js:1, a.js:2"
            ),
            "{w}"
        );
        assert!(
            w.contains("a.js:12 and 2 more; clax@1.0 serves no window.claude"),
            "{w}"
        );
    }

    #[test]
    fn a_refusal_names_what_was_asked_and_what_is_served() {
        let s = Served::from_json(r#"{"clax": ["1.0"], "db": ["1.0", "2.4"]}"#).unwrap();
        let Err(e) = check(Some(Version::FIRST), &json!({"db": {"version": "3.1"}}), &s) else {
            panic!("refused");
        };
        assert_eq!(
            e.to_string(),
            "capability db 3.1 is not served here; this Clax serves db at 1.0, 2.4"
        );
        let Err(e) = check(Some(v("2.0")), &json!({}), &s) else {
            panic!("refused");
        };
        assert_eq!(
            e.to_string(),
            "contract clax@2.0 is not served here; this Clax serves clax at 1.0"
        );
    }
}
