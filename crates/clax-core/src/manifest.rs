//! An artifact's manifest: the `clax.json` at the root of a version's
//! files, `{"contract": "clax@1.0", "capabilities": {…}}`. It is a file
//! like any other (versioned, forked, pushed), and a publish that carries
//! it takes its root contract and its `capabilities` as the declaration
//! ([`crate::publish::validate`]).

use crate::contract::{Version, parse_root, root_wire};
use crate::{CoreError, Result};
use serde_json::Value;

/// The path of an artifact's manifest among its files.
pub const MANIFEST_PATH: &str = "clax.json";

/// What a `clax.json` declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// The root contract (`"contract": "clax@1.0"`, or the legacy
    /// `"claude@0.3"`, [`Version::LEGACY`]); `None` when the file names
    /// none: a version stored with such a file is served as the legacy
    /// root is, and a publish that sends one has the root in force
    /// written into it.
    pub contract: Option<Version>,
    /// The `capabilities` object, as written.
    pub capabilities: Value,
}

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::invalid("invalid_manifest", message)
}

/// A `clax.json`: UTF-8 JSON (a leading byte-order mark is skipped), an
/// object holding `capabilities`, an object, and optionally `contract`,
/// `clax@<major>.<minor>` ([`crate::contract::parse_root`]); no other key.
/// The declaration itself is checked by [`crate::capabilities::validate`]
/// and [`crate::contract::check`], not here.
///
/// # Errors
/// `invalid_manifest` naming the first problem.
pub fn parse(bytes: &[u8]) -> Result<Manifest> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| bad("clax.json must be UTF-8"))?;
    let v: Value =
        serde_json::from_str(text).map_err(|e| bad(format!("clax.json is not JSON: {e}")))?;
    let Value::Object(mut obj) = v else {
        return Err(bad(
            "clax.json must be an object: {\"capabilities\": {...}}",
        ));
    };
    if let Some(k) = obj
        .keys()
        .find(|k| *k != "capabilities" && *k != "contract")
    {
        return Err(bad(format!(
            "clax.json holds only \"contract\" and \"capabilities\"; '{k}' is not a field of it"
        )));
    }
    let contract = match obj.remove("contract") {
        None => None,
        Some(c) => Some(c.as_str().and_then(parse_root).ok_or_else(|| {
            bad(format!(
                "clax.json's \"contract\" is \"clax@<major>.<minor>\", such as \"{}\", or \"{}\"; {c} is not",
                root_wire(Version::FIRST),
                crate::contract::LEGACY_ROOT
            ))
        })?),
    };
    match obj.remove("capabilities") {
        Some(capabilities @ Value::Object(_)) => Ok(Manifest {
            contract,
            capabilities,
        }),
        Some(_) => Err(bad("clax.json's \"capabilities\" must be an object")),
        None => Err(bad(
            "clax.json must hold \"capabilities\": {} declares none",
        )),
    }
}

/// The root contract a version's `clax.json` declares: `None` for a file
/// that names no `contract` or does not parse as a manifest (a version's
/// files are history, never refused when read), and so is legacy.
#[must_use]
pub fn root_of(bytes: &[u8]) -> Option<Version> {
    parse(bytes).ok().and_then(|m| m.contract)
}

/// The `clax.json` declaring `m`: two-space indented JSON with a trailing
/// newline, `contract` first and left out when `None`.
pub fn render(m: &Manifest) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct Wire<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        contract: Option<String>,
        capabilities: &'a Value,
    }
    let mut out = serde_json::to_vec_pretty(&Wire {
        contract: m.contract.map(root_wire),
        capabilities: &m.capabilities,
    })
    .expect("a JSON value serializes");
    out.push(b'\n');
    out
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;

    fn code(bytes: &[u8]) -> Option<&'static str> {
        match parse(bytes) {
            Ok(_) => None,
            Err(CoreError::Invalid { code, .. }) => Some(code),
            Err(e) => panic!("{e:?}"),
        }
    }

    fn caps(bytes: &[u8]) -> Value {
        parse(bytes).unwrap().capabilities
    }

    #[test]
    fn a_manifest_is_an_object_of_capabilities_and_an_optional_contract() {
        assert_eq!(caps(br#"{"capabilities":{}}"#), json!({}));
        assert_eq!(
            caps(b"\xEF\xBB\xBF{\"capabilities\": {\"db\": {}}}\n"),
            json!({"db": {}})
        );
        for bad in [
            &b"[]"[..],
            b"{}",
            br#"{"capabilities":[]}"#,
            br#"{"capabilities":null}"#,
            br#"{"capabilities":{},"x":1}"#,
            br#"{"contract":"clax@1.0","capabilities":{},"x":1}"#,
            br#"{"contract":"clax@1.0"}"#,
            b"\xff\xfe{}",
            b"{\"capabilities\":",
            b"",
        ] {
            assert_eq!(
                code(bad),
                Some("invalid_manifest"),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn a_versions_root_is_its_files_contract_else_none() {
        assert_eq!(
            root_of(br#"{"contract":"clax@1.0","capabilities":{}}"#),
            Some(Version::FIRST)
        );
        assert_eq!(root_of(br#"{"capabilities":{}}"#), None);
        assert_eq!(root_of(b"not json"), None);
    }

    #[test]
    fn the_root_contract_is_clax_at_a_version() {
        let m = parse(br#"{"contract":"clax@1.0","capabilities":{}}"#).unwrap();
        assert_eq!(m.contract, Some(Version::FIRST));
        assert_eq!(m.capabilities, json!({}));
        assert_eq!(parse(br#"{"capabilities":{}}"#).unwrap().contract, None);
        assert_eq!(
            parse(br#"{"contract":"clax@2.13","capabilities":{}}"#)
                .unwrap()
                .contract,
            Some(Version {
                major: 2,
                minor: 13
            })
        );
        for bad in [
            &br#"{"contract":"clax@1","capabilities":{}}"#[..],
            br#"{"contract":"clax@01.0","capabilities":{}}"#,
            br#"{"contract":"claude@0.2.61","capabilities":{}}"#,
            br#"{"contract":"0.3.0","capabilities":{}}"#,
            br#"{"contract":7,"capabilities":{}}"#,
            br#"{"contract":null,"capabilities":{}}"#,
        ] {
            assert_eq!(
                code(bad),
                Some("invalid_manifest"),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn render_round_trips() {
        let m = Manifest {
            contract: None,
            capabilities: json!({"db": {"rules": []}, "user": {"scopes": ["profile"]}}),
        };
        let bytes = render(&m);
        assert_eq!(parse(&bytes).unwrap(), m);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.ends_with("}\n"), "{text:?}");
        assert!(
            text.starts_with("{\n  \"capabilities\": {\n    \""),
            "{text:?}"
        );
        assert_eq!(
            render(&Manifest {
                contract: None,
                capabilities: json!({})
            }),
            b"{\n  \"capabilities\": {}\n}\n"
        );
        let m = Manifest {
            contract: Some(Version::FIRST),
            capabilities: json!({"db": {"version": "1.0"}}),
        };
        let bytes = render(&m);
        assert_eq!(parse(&bytes).unwrap(), m);
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .starts_with("{\n  \"contract\": \"clax@1.0\",\n  \"capabilities\": {"),
        );
    }
}
