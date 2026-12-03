//! The version of the Pack API a pack names (Pack API reference, section
//! 2.3), and what each version has.

use std::fmt;

/// A version of the Pack API, `major.minor`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl Version {
    /// Pack API 1.0.
    pub const V1_0: Version = Version { major: 1, minor: 0 };
    /// Pack API 1.1: 1.0 and evals (the reference's section 7.7).
    pub const V1_1: Version = Version { major: 1, minor: 1 };

    /// Reads `major.minor`: two numbers in decimal, without leading
    /// zeros, each at most nine digits.
    #[must_use]
    pub fn parse(s: &str) -> Option<Version> {
        let (major, minor) = s.split_once('.')?;
        Some(Version {
            major: number(major)?,
            minor: number(minor)?,
        })
    }
}

/// One number of a version: `0`, or up to nine digits not starting `0`.
fn number(s: &str) -> Option<u32> {
    let digits = !s.is_empty() && s.len() <= 9 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The versions this build speaks: for each major it has, the highest
/// minor. A build goes on speaking every major it has shipped.
pub const SPOKEN: &[Version] = &[Version::V1_1];

/// Why a version this build reads is not one it takes (section 2.3).
///
/// # Errors
/// The message of an `unsupported_version` refusal: for a major not
/// spoken, the versions spoken; for a minor above the highest, which
/// minor this build has and that one speaking `version` is needed.
pub fn supported(version: Version) -> Result<(), String> {
    let spoken = SPOKEN
        .iter()
        .map(|v| {
            if v.minor == 0 {
                v.to_string()
            } else {
                format!("{}.0 to {v}", v.major)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    match SPOKEN.iter().find(|v| v.major == version.major) {
        None => Err(format!(
            "Pack API {version} is not spoken here: this Clax speaks {spoken}"
        )),
        Some(highest) if version.minor > highest.minor => Err(format!(
            "Pack API {version} is newer than this Clax, which has {highest} of major {}: the pack needs a Clax that speaks {version}",
            version.major
        )),
        Some(_) => Ok(()),
    }
}

/// A member of an object of a pack's files, and the version that added
/// it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Member {
    pub name: &'static str,
    pub since: Version,
}

const fn since_1_0(name: &'static str) -> Member {
    Member {
        name,
        since: Version::V1_0,
    }
}

const fn since_1_1(name: &'static str) -> Member {
    Member {
        name,
        since: Version::V1_1,
    }
}

/// The members of each object a pack's files have, by version. A member
/// is known to a pack that names a version at or above its `since`: a
/// member a later version adds is an unknown member of a pack that names
/// an earlier one. A later minor version adds its members here.
pub(crate) mod members {
    use super::{Member, since_1_0, since_1_1};

    pub const PACK: &[Member] = &[
        since_1_0("clax_pack"),
        since_1_0("needs"),
        since_1_0("data"),
        since_1_0("page"),
    ];
    pub const NEEDS: &[Member] = &[since_1_0("db"), since_1_0("packs")];
    pub const NEEDS_DB: &[Member] = &[since_1_0("read"), since_1_0("write")];
    pub const SKILL: &[Member] = &[
        since_1_0("description"),
        since_1_0("about"),
        since_1_0("text"),
    ];
    pub const AGENT: &[Member] = &[
        since_1_0("kind"),
        since_1_0("allow"),
        since_1_0("model"),
        since_1_0("limits"),
        since_1_0("words"),
        since_1_0("start"),
    ];
    pub const LIMITS: &[Member] = &[
        since_1_0("max_steps"),
        since_1_0("max_run_credits"),
        since_1_0("max_run_minutes"),
    ];
    pub const REFERENCE: &[Member] = &[since_1_0("file")];
    pub const CASE: &[Member] = &[
        since_1_0("test"),
        since_1_0("documents"),
        since_1_0("args"),
        since_1_0("expect"),
    ];
    pub const EXPECT: &[Member] = &[
        since_1_0("result"),
        since_1_0("error"),
        since_1_0("documents"),
    ];
    /// The members of a variant document (section 6.2). A variant names no
    /// version: it is read as the one version whose variants this build
    /// writes, [`super::Version::V1_0`].
    pub const VARIANT: &[Member] = &[
        since_1_0("base"),
        since_1_0("allow"),
        since_1_0("model"),
        since_1_0("limits"),
        since_1_0("words"),
        since_1_0("start"),
    ];

    /// The members of an eval (section 7.7), added in 1.1.
    pub const EVAL: &[Member] = &[
        since_1_1("eval"),
        since_1_1("request"),
        since_1_1("fixture"),
        since_1_1("page"),
        since_1_1("expect"),
        since_1_1("trials"),
        since_1_1("pass"),
        since_1_1("tiers"),
    ];
    /// The members of an eval's `expect`.
    pub const EVAL_EXPECT: &[Member] = &[
        since_1_1("result"),
        since_1_1("documents"),
        since_1_1("calls"),
        since_1_1("cost"),
    ];
    /// The members of an eval's `expect.calls`.
    pub const EVAL_CALLS: &[Member] = &[since_1_1("never"), since_1_1("always")];
    /// The members of an eval's `expect.cost`.
    pub const EVAL_COST: &[Member] = &[since_1_1("steps")];
    /// The members of an eval's `expect.cost.steps`.
    pub const EVAL_STEPS: &[Member] = &[since_1_1("max")];
    /// The members of an assertion of an eval's `expect.documents`.
    pub const EVAL_COUNT: &[Member] = &[
        since_1_1("collection"),
        since_1_1("where"),
        since_1_1("count"),
    ];
    /// The members of an answer of an eval's `page`.
    pub const PAGE_ANSWER: &[Member] = &[
        since_1_1("op"),
        since_1_1("args"),
        since_1_1("answer"),
        since_1_1("error"),
    ];

    /// The members of a case reserved for a later minor version (section
    /// 7.5): refused with `reserved_field` by a pack that names a version
    /// that has none of them, in an eval ([`EVAL`]) or a library test
    /// ([`CASE`]), and in 1.1 and later, by a library test that names a
    /// member of an eval, an unknown member (`unknown_field`). When a
    /// version adds one, a table of that version names it.
    pub const CASE_RESERVED: &[&str] = &[
        "eval", "request", "page", "trials", "pass", "tiers", "replay", "script", "fixture",
    ];
    /// The members of a case's `expect` reserved the same way.
    pub const EXPECT_RESERVED: &[&str] = &["calls", "cost"];
}

/// Whether `name` is a member of `table` in `version`.
pub(crate) fn known(table: &[Member], name: &str, version: Version) -> bool {
    table.iter().any(|m| m.name == name && m.since <= version)
}
