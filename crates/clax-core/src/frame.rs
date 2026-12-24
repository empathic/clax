//! The `frame` capability: which claxen an artifact frames (`frame.sites`)
//! and who may frame it (`frame.share`).
//!
//! ```json
//! {"frame": {"sites": ["8r4m0nay3c5v"]}}
//! {"frame": {"share": ["7q3k9mzx2b4t"]}}
//! {"frame": {"share": "*"}}
//! ```
//!
//! Each list is shaped as `db.read` is ([`crate::db::ReadDecl`]): at most
//! [`MAX_FRAME_IDS`] artifact IDs, repeats included, never the artifact's
//! own ID, a repeated ID kept once. `frame.share` may instead be `"*"`,
//! any site. `frame` takes only `sites`, `share` and `version`.
//! `frame.sites` waits for approval entry by entry, as `net.hosts` does
//! ([`crate::capabilities::pending`]); `frame.share` never waits.

use crate::db::ids_at;
use crate::{ArtifactId, CoreError, Result};
use serde_json::Value;

/// Most artifact IDs in `frame.sites` and in a `frame.share` list, each.
pub const MAX_FRAME_IDS: usize = crate::db::MAX_READ_IDS;

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::invalid("invalid_capabilities", message)
}

/// Who a declaration lets frame its artifact: its `frame.share`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum FrameShare {
    /// No `frame.share` (or an empty list): only the Clax shell frames it.
    #[default]
    None,
    /// The listed artifacts, each by ID, in first mention order.
    These(Vec<ArtifactId>),
    /// `"*"`: any site.
    Anyone,
}

/// A parsed `frame` declaration.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
struct FrameDecl {
    sites: Vec<ArtifactId>,
    share: FrameShare,
}

fn to_ids(ids: Vec<String>) -> Vec<ArtifactId> {
    ids.iter()
        .filter_map(|s| ArtifactId::parse(s).ok())
        .collect()
}

/// Parses `caps.frame`, refusing a list that names `own` when it is given.
fn parse(caps: &Value, own: Option<&str>) -> Result<FrameDecl> {
    let Some(frame) = caps.get("frame") else {
        return Ok(FrameDecl::default());
    };
    let Some(obj) = frame.as_object() else {
        return Err(bad("frame must be an object ({} for defaults)"));
    };
    if let Some(k) = obj
        .keys()
        .find(|k| !matches!(k.as_str(), "sites" | "share" | "version"))
    {
        return Err(bad(format!(
            "frame has unknown field '{k}'; it takes only sites, share and version"
        )));
    }
    if obj.get("sites").is_some_and(|s| s.as_str() == Some("*")) {
        return Err(bad(
            "frame.sites must be an array of artifact IDs; \"*\" is for frame.share alone",
        ));
    }
    let sites = to_ids(ids_at(obj.get("sites"), "frame.sites", own)?);
    let share = match obj.get("share") {
        Some(Value::String(s)) if s == "*" => FrameShare::Anyone,
        Some(Value::String(_)) => {
            return Err(bad(
                "frame.share must be an array of artifact IDs, or \"*\" for any site",
            ));
        }
        v => match to_ids(ids_at(v, "frame.share", own)?) {
            ids if ids.is_empty() => FrameShare::None,
            ids => FrameShare::These(ids),
        },
    };
    Ok(FrameDecl { sites, share })
}

/// Every check of `caps.frame` but the one against the artifact's own ID:
/// what [`crate::capabilities::validate`] runs, for a declaration whose
/// artifact has no ID yet.
///
/// # Errors
/// `invalid_capabilities` naming the problem.
pub fn check(caps: &Value) -> Result<()> {
    parse(caps, None).map(|_| ())
}

/// [`check`], and also that neither list names `own`, the artifact's ID.
///
/// # Errors
/// `invalid_capabilities` naming the problem.
pub fn check_for(caps: &Value, own: &str) -> Result<()> {
    parse(caps, Some(own)).map(|_| ())
}

/// The artifacts `caps` frames: its `frame.sites`, each once, in first
/// mention order. Empty when `caps` declares none, and when its `frame`
/// does not pass [`check`] (a stored declaration was validated; nothing
/// malformed is ever read as a site). Applied to the active declaration
/// ([`crate::capabilities::in_force`]), these are the approved sites.
#[must_use]
pub fn frame_sites(caps: &Value) -> Vec<ArtifactId> {
    parse(caps, None).map(|d| d.sites).unwrap_or_default()
}

/// Who `caps` lets frame its artifact: its `frame.share`.
/// [`FrameShare::None`] when it declares none, an empty list, or a `frame`
/// that does not pass [`check`].
#[must_use]
pub fn frame_share(caps: &Value) -> FrameShare {
    parse(caps, None).map(|d| d.share).unwrap_or_default()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{FrameShare, MAX_FRAME_IDS, check, check_for, frame_share, frame_sites};
    use crate::ArtifactId;
    use serde_json::json;

    const A: &str = "7q3k9mzx2b4t";
    const B: &str = "8r4m0nay3c5v";

    fn id(s: &str) -> ArtifactId {
        ArtifactId::parse(s).unwrap()
    }

    fn message(e: crate::CoreError) -> String {
        match e {
            crate::CoreError::Invalid {
                code: "invalid_capabilities",
                message,
            } => message,
            other => panic!("not invalid_capabilities: {other:?}"),
        }
    }

    #[test]
    fn accepts_the_declared_shapes() {
        for ok in [
            json!({}),
            json!({"frame": {}}),
            json!({"frame": {"sites": [B]}}),
            json!({"frame": {"share": [B]}}),
            json!({"frame": {"share": "*"}}),
            json!({"frame": {"version": "1.0", "sites": [B, B], "share": "*"}}),
            json!({"frame": {"sites": vec![B; MAX_FRAME_IDS]}}),
        ] {
            check_for(&ok, A).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
    }

    #[test]
    fn refuses_what_is_not_the_shape() {
        let many: Vec<String> = vec![B.to_string(); MAX_FRAME_IDS + 1];
        for (bad, says) in [
            (json!({"frame": []}), "frame must be an object"),
            (json!({"frame": {"hosts": [B]}}), "unknown field 'hosts'"),
            (json!({"frame": {"sites": "*"}}), "\"*\" is for frame.share"),
            (
                json!({"frame": {"sites": B}}),
                "frame.sites must be an array",
            ),
            (
                json!({"frame": {"sites": ["nope"]}}),
                "'nope' is not an artifact ID",
            ),
            (json!({"frame": {"sites": [7]}}), "frame.sites[0]"),
            (json!({"frame": {"sites": many.clone()}}), "at most 16"),
            (json!({"frame": {"share": many}}), "at most 16"),
            (json!({"frame": {"share": "any"}}), "or \"*\" for any site"),
            (
                json!({"frame": {"share": {}}}),
                "frame.share must be an array",
            ),
            (
                json!({"frame": {"share": ["https://x.example.com"]}}),
                "is not an artifact ID",
            ),
        ] {
            let m = message(check(&bad).unwrap_err());
            assert!(m.contains(says), "{bad}: {m}");
        }
    }

    #[test]
    fn a_list_naming_its_own_artifact_is_refused_where_the_id_is_known() {
        for caps in [
            json!({"frame": {"sites": [B, A]}}),
            json!({"frame": {"share": [A]}}),
        ] {
            assert!(check(&caps).is_ok(), "{caps}");
            let m = message(check_for(&caps, A).unwrap_err());
            assert!(m.contains("names this artifact itself"), "{m}");
        }
    }

    #[test]
    fn the_accessors_read_each_id_once_and_nothing_malformed() {
        let caps = json!({"frame": {"sites": [B, A, B], "share": [A]}});
        assert_eq!(frame_sites(&caps), vec![id(B), id(A)]);
        assert_eq!(frame_share(&caps), FrameShare::These(vec![id(A)]));
        assert_eq!(
            frame_share(&json!({"frame": {"share": "*"}})),
            FrameShare::Anyone
        );
        for none in [
            json!({}),
            json!(null),
            json!({"frame": {}}),
            json!({"frame": {"share": []}}),
            json!({"frame": {"sites": ["nope", B], "share": [A]}}),
            json!({"frame": {"sites": "*"}}),
            json!({"frame": 7}),
        ] {
            assert!(frame_sites(&none).is_empty(), "{none}");
            assert_eq!(frame_share(&none), FrameShare::None, "{none}");
        }
    }
}
