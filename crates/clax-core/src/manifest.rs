//! An artifact's manifest: the `clax.json` at the root of a version's
//! files, `{"contract": "clax@1.0", "capabilities": {…}, "packs": […]}`.
//! It is a file like any other (versioned, forked, pushed), and a publish
//! that carries it takes its root contract and its `capabilities` as the
//! declaration ([`crate::publish::validate`]). `packs` names the packs,
//! directories under `packs/`, the artifact carries (the Pack API
//! reference, `docs/superpowers/specs/2026-12-14-packs-v0/pack-api.md`);
//! this module checks only its shape, not that the packs exist.

use crate::contract::{Version, parse_root, root_wire};
use crate::{CoreError, Result};
use serde::Serialize;
use serde_json::Value;

/// The path of an artifact's manifest among its files.
pub const MANIFEST_PATH: &str = "clax.json";

/// Most bytes of a pack's name in `packs`.
pub const MAX_PACK_NAME_BYTES: usize = 64;

/// What a `clax.json` declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// The root contract (`"contract": "clax@1.0"`, or the legacy
    /// `"claude@0.3"`, [`Version::LEGACY`]); `None` when the file names
    /// none: a version stored with such a file is served as the legacy
    /// root is, and a publish that sends one has the root in force
    /// written into it.
    pub contract: Option<Version>,
    /// The `capabilities` object, as written: `{}` when the file has
    /// `packs` and no `capabilities`.
    pub capabilities: Value,
    /// The packs the file names in `packs`, in its order, each once: a
    /// lowercase word ([`is_pack_name`]); `None` when it has no `packs`.
    pub packs: Option<Vec<String>>,
}

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::invalid("invalid_manifest", message)
}

/// A `clax.json`: UTF-8 JSON (a leading byte-order mark is skipped), an
/// object holding `capabilities`, an object, `packs` or both, and
/// optionally `contract`, `clax@<major>.<minor>`
/// ([`crate::contract::parse_root`]); no other key. `packs` is an array of
/// pack names ([`is_pack_name`]), none repeated. The declaration itself is
/// checked by [`crate::capabilities::validate`] and
/// [`crate::contract::check`], not here.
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
        .find(|k| *k != "capabilities" && *k != "contract" && *k != "packs")
    {
        return Err(bad(format!(
            "clax.json holds only \"contract\", \"capabilities\" and \"packs\"; '{k}' is not a field of it"
        )));
    }
    let packs = obj.remove("packs").map(read_packs).transpose()?;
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
    let capabilities = match obj.remove("capabilities") {
        Some(capabilities @ Value::Object(_)) => capabilities,
        Some(_) => return Err(bad("clax.json's \"capabilities\" must be an object")),
        None if packs.is_some() => Value::Object(serde_json::Map::new()),
        None => {
            return Err(bad(
                "clax.json must hold \"capabilities\": {} declares none",
            ));
        }
    };
    Ok(Manifest {
        contract,
        capabilities,
        packs,
    })
}

fn read_packs(v: Value) -> Result<Vec<String>> {
    let Value::Array(items) = v else {
        return Err(bad("clax.json's \"packs\" must be an array of pack names"));
    };
    let mut packs: Vec<String> = Vec::with_capacity(items.len());
    for (i, item) in items.into_iter().enumerate() {
        let Value::String(name) = item else {
            return Err(bad(format!("clax.json's \"packs\"[{i}] must be a string")));
        };
        if !is_pack_name(&name) {
            return Err(bad(format!(
                "clax.json's \"packs\"[{i}] '{name}' is not a pack name: one lowercase word, a letter then letters and digits, at most {MAX_PACK_NAME_BYTES} bytes"
            )));
        }
        if packs.contains(&name) {
            return Err(bad(format!("clax.json's \"packs\" names '{name}' twice")));
        }
        packs.push(name);
    }
    Ok(packs)
}

/// Whether `name` is a pack's name: `[a-z][a-z0-9]*`, at most
/// [`MAX_PACK_NAME_BYTES`] bytes.
#[must_use]
pub fn is_pack_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_PACK_NAME_BYTES
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// The root contract a version's `clax.json` declares: `None` for a file
/// that names no `contract` or does not parse as a manifest (a version's
/// files are history, never refused when read), and so is legacy.
#[must_use]
pub fn root_of(bytes: &[u8]) -> Option<Version> {
    parse(bytes).ok().and_then(|m| m.contract)
}

/// The `clax.json` declaring `m`: two-space indented JSON with a trailing
/// newline, `contract` first and left out when `None`, then
/// `capabilities`, then `packs` when the manifest has it.
pub fn render(m: &Manifest) -> Vec<u8> {
    #[derive(Serialize)]
    struct Wire<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        contract: Option<String>,
        capabilities: &'a Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        packs: Option<&'a Vec<String>>,
    }
    let mut out = serde_json::to_vec_pretty(&Wire {
        contract: m.contract.map(root_wire),
        capabilities: &m.capabilities,
        packs: m.packs.as_ref(),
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
            br#"{"packs":[],"x":1}"#,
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

    fn message(bytes: &[u8]) -> String {
        match parse(bytes) {
            Err(CoreError::Invalid { message, .. }) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn packs_are_named_and_make_capabilities_optional() {
        assert_eq!(
            parse(br#"{"packs": ["board", "tasks2"]}"#).unwrap(),
            Manifest {
                contract: None,
                capabilities: json!({}),
                packs: Some(vec!["board".into(), "tasks2".into()]),
            }
        );
        assert_eq!(
            parse(br#"{"contract": "clax@1.0", "packs": []}"#).unwrap(),
            Manifest {
                contract: Some(Version::FIRST),
                capabilities: json!({}),
                packs: Some(vec![]),
            }
        );
        assert_eq!(parse(br#"{"capabilities": {}}"#).unwrap().packs, None);
        let long = "a".repeat(MAX_PACK_NAME_BYTES);
        let at_limit = format!(r#"{{"packs": ["{long}"]}}"#);
        assert_eq!(
            parse(at_limit.as_bytes()).unwrap().packs.unwrap(),
            std::slice::from_ref(&long)
        );
        let over = format!(r#"{{"packs": ["{long}b"]}}"#);
        for (bad, says) in [
            (r#"{"packs": null}"#, "\"packs\" must be an array"),
            (r#"{"packs": {"board": 1}}"#, "\"packs\" must be an array"),
            (r#"{"packs": "board"}"#, "\"packs\" must be an array"),
            (r#"{"packs": [1]}"#, "[0] must be a string"),
            (r#"{"packs": ["Board"]}"#, "is not a pack name"),
            (r#"{"packs": ["9lives"]}"#, "is not a pack name"),
            (r#"{"packs": ["my-pack"]}"#, "is not a pack name"),
            (r#"{"packs": ["../x"]}"#, "is not a pack name"),
            (over.as_str(), "is not a pack name"),
            (r#"{"packs": ["a", "b", "a"]}"#, "names 'a' twice"),
            (
                r#"{"capabilities": [], "packs": []}"#,
                "\"capabilities\" must be an object",
            ),
        ] {
            assert_eq!(code(bad.as_bytes()), Some("invalid_manifest"), "{bad}");
            let m = message(bad.as_bytes());
            assert!(m.contains(says), "{bad}: {m}");
        }
    }

    #[test]
    fn render_keeps_packs_after_capabilities() {
        let m = Manifest {
            contract: Some(Version::FIRST),
            capabilities: json!({"db": {}}),
            packs: Some(vec!["board".into()]),
        };
        let bytes = render(&m);
        assert_eq!(parse(&bytes).unwrap(), m);
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "{\n  \"contract\": \"clax@1.0\",\n  \"capabilities\": {\n    \"db\": {}\n  },\n  \"packs\": [\n    \"board\"\n  ]\n}\n"
        );
    }

    #[test]
    fn render_round_trips() {
        let m = Manifest {
            contract: None,
            packs: None,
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
                packs: None,
                capabilities: json!({})
            }),
            b"{\n  \"capabilities\": {}\n}\n"
        );
        let m = Manifest {
            contract: Some(Version::FIRST),
            packs: None,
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
