//! Version tags: lightweight per-artifact freeform labels on specific
//! versions (`v1.0`, `demo`, `approved`, `rc1`). Unlike instance-wide
//! artifact tags ([`crate::tags`]), version tags are created on the fly
//! without instance-owner setup and belong strictly to one artifact's
//! versions. The rules here need no database; the store keeps them
//! (`clax_store::version_tags`).

use crate::error::{CoreError, Result};
use std::collections::HashSet;

/// The longest version tag, in Unicode scalar values, after trimming.
pub const MAX_TAG_CHARS: usize = 64;

/// The most tags one version carries.
pub const MAX_VERSION_TAGS: usize = 20;

/// `name` as version tags are compared: trimmed and lowercased, so two
/// spellings that differ only in case are one tag.
pub fn fold(name: &str) -> String {
    name.trim().to_lowercase()
}

/// `raw` as a version tag: trimmed, 1 to [`MAX_TAG_CHARS`] Unicode scalar
/// values, with no control character, no hidden format character
/// ([`crate::text::is_hidden_char`]), and no `/` (so `DELETE .../tags/{tag}`
/// always addresses one unambiguous path segment).
///
/// # Errors
/// `invalid_tag` naming what is wrong.
pub fn check_tag(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(CoreError::invalid(
            "invalid_tag",
            "a version tag is not blank",
        ));
    }
    if name.chars().count() > MAX_TAG_CHARS {
        return Err(CoreError::invalid(
            "invalid_tag",
            format!("a version tag is at most {MAX_TAG_CHARS} characters"),
        ));
    }
    if name
        .chars()
        .any(|c| c.is_control() || crate::text::is_hidden_char(c))
    {
        return Err(CoreError::invalid(
            "invalid_tag",
            "a version tag holds no control or hidden format character",
        ));
    }
    if name.contains('/') {
        return Err(CoreError::invalid(
            "invalid_tag",
            "a version tag cannot contain '/'",
        ));
    }
    Ok(name.to_string())
}

/// Validates every entry in `raw` with [`check_tag`], deduplicates
/// case-insensitively on [`fold`] (first spelling wins), refuses more than
/// [`MAX_VERSION_TAGS`] unique tags, and returns them sorted by
/// `(fold(t), t)`.
///
/// # Errors
/// `invalid_tag` for a bad tag; `too_many_tags` past [`MAX_VERSION_TAGS`].
pub fn check_tag_list(raw: &[String]) -> Result<Vec<String>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let tag = check_tag(item)?;
        let key = fold(&tag);
        if seen.insert(key) {
            out.push(tag);
        }
    }
    if out.len() > MAX_VERSION_TAGS {
        return Err(CoreError::invalid(
            "too_many_tags",
            format!("a version carries at most {MAX_VERSION_TAGS} tags"),
        ));
    }
    out.sort_by_cached_key(|t| (fold(t), t.clone()));
    Ok(out)
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_trimmed_bounded_plain_and_without_slash() {
        assert_eq!(check_tag("  v1.0-rc.1  ").unwrap(), "v1.0-rc.1");
        assert_eq!(check_tag("ready for review").unwrap(), "ready for review");
        assert_eq!(check_tag(&"x".repeat(MAX_TAG_CHARS)).unwrap().len(), 64);
        // 64 Unicode scalar values, not bytes.
        assert!(check_tag(&"é".repeat(MAX_TAG_CHARS)).is_ok());
        assert!(check_tag(&"é".repeat(MAX_TAG_CHARS + 1)).is_err());
        // Joiners and direction marks are allowed, matching clax_core::tags.
        assert!(check_tag("a\u{200d}b").is_ok());

        for bad in [
            "",
            "   ",
            "a\nb",
            "a\tb",
            "a\0b",
            "a\u{200b}b",
            "a\u{202e}b",
            "release/v1",
            "/",
            &"x".repeat(MAX_TAG_CHARS + 1),
        ] {
            let err = check_tag(bad).unwrap_err();
            assert!(
                matches!(
                    err,
                    CoreError::Invalid {
                        code: "invalid_tag",
                        ..
                    }
                ),
                "{bad:?}: {err}"
            );
        }
    }

    #[test]
    fn lists_dedup_preserving_first_spelling_sort_and_enforce_cap() {
        let input: Vec<String> = ["Demo", "v1.0", "demo", "  DEMO ", "alpha"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(check_tag_list(&input).unwrap(), ["alpha", "Demo", "v1.0"]);

        let at_cap: Vec<String> = (1..=MAX_VERSION_TAGS).map(|i| format!("t{i:02}")).collect();
        assert_eq!(check_tag_list(&at_cap).unwrap().len(), MAX_VERSION_TAGS);

        // Duplicates don't push an otherwise valid list over the cap.
        let mut with_dups = at_cap.clone();
        with_dups.push("T01".to_string());
        assert_eq!(check_tag_list(&with_dups).unwrap().len(), MAX_VERSION_TAGS);

        let mut over_cap = at_cap;
        over_cap.push("extra".to_string());
        let err = check_tag_list(&over_cap).unwrap_err();
        assert!(
            matches!(
                err,
                CoreError::Invalid {
                    code: "too_many_tags",
                    ..
                }
            ),
            "{err}"
        );
    }
}
