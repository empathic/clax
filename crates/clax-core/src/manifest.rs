//! An artifact's manifest: the `clax.json` at the root of a version's
//! files, `{"capabilities": {…}, "bot": {"packs": […]}}`. It is a file like
//! any other (versioned, forked, pushed), and a publish that carries it
//! takes its `capabilities` as the declaration
//! ([`crate::publish::validate`]). `bot` names the packs, directories under
//! `packs/`, that ClaxBot may use on the artifact; this module checks only
//! its shape, not that the packs exist.
//!
//! Clax writes `clax.json` itself when a declaration comes without it (a
//! publish's `capabilities` argument, a restore's declaration): it writes
//! the new `capabilities` over the file it replaces ([`render_over`]), so
//! a writer that changes only the declaration keeps `bot`.

use crate::{CoreError, Result};
use serde::Serialize;
use serde_json::Value;

/// The path of an artifact's manifest among its files.
pub const MANIFEST_PATH: &str = "clax.json";

/// Most bytes of a pack's name in `bot.packs`.
pub const MAX_PACK_NAME_BYTES: usize = 64;

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::invalid("invalid_manifest", message)
}

/// A `clax.json`, as [`read`] reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// The declaration, an object (checked by
    /// [`crate::capabilities::validate`], not here): `{}` when the file has
    /// `bot` and no `capabilities`.
    pub capabilities: Value,
    /// The file's `bot` member, when it has one.
    pub bot: Option<Bot>,
}

/// A `clax.json`'s `bot` member: `{"packs": [<name>, …]}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Bot {
    /// The packs named, in the file's order, each once: a lowercase word
    /// ([`is_pack_name`]).
    pub packs: Vec<String>,
}

/// Reads a `clax.json`: UTF-8 JSON (a leading byte-order mark is skipped),
/// an object holding `capabilities`, `bot` or both and nothing else.
/// `capabilities` is an object; `bot` is an object whose one member,
/// `packs`, is an array of pack names ([`is_pack_name`]), none repeated.
///
/// # Errors
/// `invalid_manifest` naming the first problem.
pub fn read(bytes: &[u8]) -> Result<Manifest> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| bad("clax.json must be UTF-8"))?;
    let v: Value =
        serde_json::from_str(text).map_err(|e| bad(format!("clax.json is not JSON: {e}")))?;
    let Value::Object(mut obj) = v else {
        return Err(bad(
            "clax.json must be an object: {\"capabilities\": {...}}",
        ));
    };
    if let Some(k) = obj.keys().find(|k| *k != "capabilities" && *k != "bot") {
        return Err(bad(format!(
            "clax.json holds only \"capabilities\" and \"bot\"; '{k}' is not a field of it"
        )));
    }
    let bot = obj.remove("bot").map(read_bot).transpose()?;
    let capabilities = match obj.remove("capabilities") {
        Some(caps @ Value::Object(_)) => caps,
        Some(_) => return Err(bad("clax.json's \"capabilities\" must be an object")),
        None if bot.is_some() => Value::Object(Default::default()),
        None => {
            return Err(bad(
                "clax.json must hold \"capabilities\": {} declares none",
            ));
        }
    };
    Ok(Manifest { capabilities, bot })
}

fn read_bot(v: Value) -> Result<Bot> {
    let Value::Object(mut obj) = v else {
        return Err(bad(
            "clax.json's \"bot\" must be an object: {\"packs\": [...]}",
        ));
    };
    if let Some(k) = obj.keys().find(|k| *k != "packs") {
        return Err(bad(format!(
            "clax.json's \"bot\" holds only \"packs\"; '{k}' is not a field of it"
        )));
    }
    let Some(Value::Array(items)) = obj.remove("packs") else {
        return Err(bad(
            "clax.json's \"bot\" must hold \"packs\", an array of pack names",
        ));
    };
    let mut packs: Vec<String> = Vec::with_capacity(items.len());
    for (i, item) in items.into_iter().enumerate() {
        let Value::String(name) = item else {
            return Err(bad(format!(
                "clax.json's \"bot\".\"packs\"[{i}] must be a string"
            )));
        };
        if !is_pack_name(&name) {
            return Err(bad(format!(
                "clax.json's \"bot\".\"packs\"[{i}] '{name}' is not a pack name: one lowercase word, a letter then letters and digits, at most {MAX_PACK_NAME_BYTES} bytes"
            )));
        }
        if packs.contains(&name) {
            return Err(bad(format!(
                "clax.json's \"bot\".\"packs\" names '{name}' twice"
            )));
        }
        packs.push(name);
    }
    Ok(Bot { packs })
}

/// Whether `name` is a pack's name: `[a-z][a-z0-9]*`, at most
/// [`MAX_PACK_NAME_BYTES`] bytes.
pub fn is_pack_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_PACK_NAME_BYTES
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

impl Manifest {
    /// The manifest of a version without `clax.json`, declaring `capabilities`.
    pub fn declaring(capabilities: Value) -> Manifest {
        Manifest {
            capabilities,
            bot: None,
        }
    }
}

/// What a version's files do to the `clax.json` before it.
#[derive(Clone, Debug, PartialEq)]
pub enum ManifestChange {
    /// The file is carried, or written over with new `capabilities` alone
    /// ([`render_over`]): every member beside `capabilities` is kept.
    Kept,
    /// The file is removed.
    Removed,
    /// The file is written as this manifest.
    Written(Manifest),
}

/// Whether a version declaring `capabilities` (`None`: the declaration in
/// force) with `change` to its `clax.json` changes the manifest in force:
/// the declaration `current` beside the other members of `current_file`,
/// the current version's `clax.json` (none when it is absent or no
/// manifest). Every member counts, so whoever may change the declaration
/// is whoever may change any member, `bot` included.
pub fn changes(
    current: &Value,
    current_file: Option<&[u8]>,
    capabilities: Option<&Value>,
    change: &ManifestChange,
) -> bool {
    let before = Manifest {
        capabilities: current.clone(),
        ..current_file
            .and_then(|b| read(b).ok())
            .unwrap_or_else(|| Manifest::declaring(Value::Null))
    };
    let after = match change {
        ManifestChange::Kept => Manifest {
            capabilities: capabilities.unwrap_or(current).clone(),
            ..before.clone()
        },
        ManifestChange::Removed => Manifest::declaring(
            capabilities
                .cloned()
                .unwrap_or_else(|| Value::Object(Default::default())),
        ),
        ManifestChange::Written(m) => m.clone(),
    };
    before != after
}

/// The `capabilities` object of a `clax.json` ([`read`]): `{}` for a file
/// with `bot` and no `capabilities`.
///
/// # Errors
/// `invalid_manifest` naming the first problem.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    read(bytes).map(|m| m.capabilities)
}

/// The `clax.json` declaring `caps`: two-space indented JSON with a
/// trailing newline.
pub fn render(caps: &Value) -> Vec<u8> {
    render_over(caps, None)
}

/// The `clax.json` declaring `caps` that replaces `previous`: when
/// `previous` is a manifest ([`read`]) holding `bot`, that `bot` follows
/// `capabilities` unchanged; otherwise it is [`render`]`(caps)`. A
/// `previous` that is no manifest (a page's own file from before
/// manifests) has nothing to keep.
pub fn render_over(caps: &Value, previous: Option<&[u8]>) -> Vec<u8> {
    #[derive(Serialize)]
    struct Out<'a> {
        capabilities: &'a Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        bot: Option<Bot>,
    }
    let bot = previous.and_then(|b| read(b).ok()).and_then(|m| m.bot);
    let mut out = serde_json::to_vec_pretty(&Out {
        capabilities: caps,
        bot,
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

    fn message(bytes: &[u8]) -> String {
        match read(bytes) {
            Err(CoreError::Invalid { message, .. }) => message,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_manifest_is_an_object_with_only_capabilities_and_bot() {
        assert_eq!(parse(br#"{"capabilities":{}}"#).unwrap(), json!({}));
        assert_eq!(
            parse(b"\xEF\xBB\xBF{\"capabilities\": {\"db\": {}}}\n").unwrap(),
            json!({"db": {}})
        );
        for bad in [
            &b"[]"[..],
            b"{}",
            br#"{"capabilities":[]}"#,
            br#"{"capabilities":null}"#,
            br#"{"capabilities":{},"x":1}"#,
            br#"{"bot":{"packs":[]},"x":1}"#,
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
    fn bot_names_packs_and_makes_capabilities_optional() {
        assert_eq!(
            read(br#"{"bot": {"packs": ["board", "tasks2"]}}"#).unwrap(),
            Manifest {
                capabilities: json!({}),
                bot: Some(Bot {
                    packs: vec!["board".into(), "tasks2".into()]
                }),
            }
        );
        assert_eq!(
            read(br#"{"capabilities": {"db": {}}, "bot": {"packs": []}}"#).unwrap(),
            Manifest {
                capabilities: json!({"db": {}}),
                bot: Some(Bot { packs: vec![] }),
            }
        );
        assert_eq!(read(br#"{"capabilities": {}}"#).unwrap().bot, None);
        let long = "a".repeat(MAX_PACK_NAME_BYTES);
        let at_limit = format!(r#"{{"bot": {{"packs": ["{long}"]}}}}"#);
        assert_eq!(
            read(at_limit.as_bytes()).unwrap().bot.unwrap().packs,
            std::slice::from_ref(&long)
        );
        let over = format!(r#"{{"bot": {{"packs": ["{long}b"]}}}}"#);
        for (bad, says) in [
            (r#"{"bot": null}"#, "\"bot\" must be an object"),
            (r#"{"bot": ["board"]}"#, "\"bot\" must be an object"),
            (r#"{"bot": {}}"#, "must hold \"packs\""),
            (r#"{"bot": {"packs": "board"}}"#, "must hold \"packs\""),
            (
                r#"{"bot": {"packs": [], "x": 1}}"#,
                "'x' is not a field of it",
            ),
            (r#"{"bot": {"packs": [1]}}"#, "[0] must be a string"),
            (r#"{"bot": {"packs": ["Board"]}}"#, "is not a pack name"),
            (r#"{"bot": {"packs": ["9lives"]}}"#, "is not a pack name"),
            (r#"{"bot": {"packs": ["my-pack"]}}"#, "is not a pack name"),
            (
                r#"{"bot": {"packs": ["a", ""]}}"#,
                "[1] '' is not a pack name",
            ),
            (r#"{"bot": {"packs": ["../x"]}}"#, "is not a pack name"),
            (r#"{"bot": {"packs": ["é"]}}"#, "is not a pack name"),
            (over.as_str(), "is not a pack name"),
            (r#"{"bot": {"packs": ["a", "b", "a"]}}"#, "names 'a' twice"),
            (
                r#"{"capabilities": [], "bot": {"packs": []}}"#,
                "\"capabilities\" must be an object",
            ),
        ] {
            assert_eq!(code(bad.as_bytes()), Some("invalid_manifest"), "{bad}");
            let m = message(bad.as_bytes());
            assert!(m.contains(says), "{bad}: {m}");
        }
    }

    #[test]
    fn a_change_of_bot_is_a_change_of_the_manifest() {
        use ManifestChange::{Kept, Removed, Written};
        let caps = json!({"db": {}});
        let file = br#"{"capabilities": {"db": {}}, "bot": {"packs": ["board"]}}"#;
        let with = |packs: &[&str]| {
            Written(Manifest {
                capabilities: caps.clone(),
                bot: Some(Bot {
                    packs: packs.iter().map(|p| p.to_string()).collect(),
                }),
            })
        };
        let file = Some(&file[..]);
        // Carried, written the same, or rewritten from the same declaration.
        assert!(!changes(&caps, file, None, &Kept));
        assert!(!changes(&caps, file, Some(&caps), &Kept));
        assert!(!changes(&caps, file, None, &with(&["board"])));
        // Another declaration, or another list: added, removed, reordered,
        // or none.
        assert!(changes(&caps, file, Some(&json!({})), &Kept));
        assert!(changes(&caps, file, None, &with(&["board", "notes"])));
        assert!(changes(&caps, file, None, &with(&[])));
        assert!(changes(
            &caps,
            file,
            None,
            &Written(Manifest::declaring(caps.clone()))
        ));
        assert!(changes(&caps, file, Some(&caps), &Removed));
        let two = br#"{"capabilities": {"db": {}}, "bot": {"packs": ["a", "b"]}}"#;
        assert!(changes(&caps, Some(&two[..]), None, &with(&["b", "a"])));
        // A first bot, over no file or a page's own file.
        for none in [None, Some(&br#"{"theme": "dark"}"#[..])] {
            assert!(!changes(&caps, none, None, &Kept));
            assert!(!changes(
                &caps,
                none,
                None,
                &Written(Manifest::declaring(caps.clone()))
            ));
            assert!(changes(&caps, none, None, &with(&["board"])));
        }
    }

    #[test]
    fn render_round_trips() {
        let caps = json!({"db": {"rules": []}, "user": {"scopes": ["profile"]}});
        let bytes = render(&caps);
        assert_eq!(parse(&bytes).unwrap(), caps);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.ends_with("}\n"), "{text:?}");
        assert!(
            text.starts_with("{\n  \"capabilities\": {\n    \""),
            "{text:?}"
        );
        assert_eq!(render(&json!({})), b"{\n  \"capabilities\": {}\n}\n");
    }

    #[test]
    fn render_over_keeps_the_previous_files_bot() {
        let caps = json!({"db": {}});
        let previous = br#"{"bot": {"packs": ["board", "notes"]}, "capabilities": {"user": {}}}"#;
        let bytes = render_over(&caps, Some(previous));
        assert_eq!(
            read(&bytes).unwrap(),
            Manifest {
                capabilities: caps.clone(),
                bot: Some(Bot {
                    packs: vec!["board".into(), "notes".into()]
                }),
            }
        );
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "{\n  \"capabilities\": {\n    \"db\": {}\n  },\n  \"bot\": {\n    \"packs\": [\n      \"board\",\n      \"notes\"\n    ]\n  }\n}\n"
        );
        // Nothing to keep: no file, a file without bot, or one that is no
        // manifest.
        for previous in [
            None,
            Some(&br#"{"capabilities": {"user": {}}}"#[..]),
            Some(br#"{"bot": "board"}"#),
            Some(b"<p>"),
        ] {
            assert_eq!(render_over(&caps, previous), render(&caps));
        }
    }
}
