//! `needs.db`'s collection patterns (Pack API reference, section 3).

use clax_core::db::{MAX_PATH_BYTES, Rules, USERS_PREFIX, segment_ok};
use clax_surface::json::quoted;
use std::fmt;

/// The most segments of a pattern: a collection path has an odd number
/// of segments, and a path at most `clax_core::db::MAX_SEGMENTS` (16).
pub const MAX_PATTERN_SEGMENTS: usize = 15;

/// Why a written pattern is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    /// It breaks the grammar of section 3.1 (`invalid_path`).
    Invalid(String),
    /// Its first two segments are `data` and `users`, written out: a
    /// viewer's private documents (`private_path`).
    Private(String),
}

/// A collection path in which any whole segment may be `*` (section
/// 3.1): `cards`, `boards/*/columns`, `*`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollectionPattern {
    text: String,
}

impl CollectionPattern {
    /// Reads a pattern: an odd number of segments, 1 to 15, joined by `/`,
    /// each `*` or a segment of the store's grammar
    /// (`clax_core::db::segment_ok`), at most 1,000 bytes in all; and not
    /// one that starts `data/users`.
    ///
    /// # Errors
    /// [`PatternError::Invalid`] for one that breaks the grammar, and
    /// [`PatternError::Private`] for one whose first two segments are
    /// `data` and `users`.
    pub fn parse(text: &str) -> Result<CollectionPattern, PatternError> {
        let segs: Vec<&str> = text.split('/').collect();
        let shown = quoted(text);
        if text.len() > MAX_PATH_BYTES {
            return Err(PatternError::Invalid(format!(
                "`{shown}` is not a collection pattern: it is {} bytes long, and a pattern is at most {MAX_PATH_BYTES}",
                text.len()
            )));
        }
        if let Some(seg) = segs.iter().find(|s| **s != "*" && !segment_ok(s)) {
            let why = if seg.contains('*') {
                "`*` stands for a whole segment, never part of one".to_string()
            } else {
                format!(
                    "`{}` is not a segment: 1 to 200 bytes of ASCII letters, digits and `_ - . ~ : @ +`, not `.` or `..`",
                    quoted(seg)
                )
            };
            return Err(PatternError::Invalid(format!(
                "`{shown}` is not a collection pattern: {why}"
            )));
        }
        if segs.len().is_multiple_of(2) || segs.len() > MAX_PATTERN_SEGMENTS {
            return Err(PatternError::Invalid(format!(
                "`{shown}` is not a collection pattern: it has {} segments, and a collection path has an odd number of them, 1 to {MAX_PATTERN_SEGMENTS} (an even number names a document)",
                segs.len()
            )));
        }
        if private_prefix(&segs) {
            return Err(PatternError::Private(format!(
                "`{shown}` names viewers' private documents (`{USERS_PREFIX}/…`), which a pack never reaches"
            )));
        }
        Ok(CollectionPattern {
            text: text.to_string(),
        })
    }

    /// The pattern as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the pattern covers the collection path `collection`
    /// (section 3.2): both have the same number of segments, and each
    /// segment of the pattern is `*` or equal, byte for byte, to the
    /// path's segment at the same place. A name never implies what is
    /// below it, and `*` is one segment.
    ///
    /// This is the pattern alone. What a library may reach is
    /// [`covered`], which never covers viewers' private documents.
    #[must_use]
    pub fn matches(&self, collection: &str) -> bool {
        let mut pat = self.text.split('/');
        let mut path = collection.split('/');
        loop {
            match (pat.next(), path.next()) {
                (None, None) => return true,
                (Some(p), Some(s)) if p == "*" || p == s => {}
                _ => return false,
            }
        }
    }
}

impl fmt::Display for CollectionPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// Whether a pattern's segments start with `data/users` written out.
fn private_prefix(segs: &[&str]) -> bool {
    let users: Vec<&str> = USERS_PREFIX.split('/').collect();
    segs.len() > users.len() && segs[..users.len()] == users[..]
}

/// Whether the collection path `collection` is private to viewers under
/// `rules`, the clax's own db rules: it is at or below a prefix of
/// [`Rules::self_prefixes`], `data/users` and the prefix of each
/// `{self}` rule. A collection at such a prefix holds one document for
/// each viewer, and one below it is inside a viewer's subtree.
#[must_use]
pub fn private(collection: &str, rules: &Rules) -> bool {
    let segs: Vec<&str> = collection.split('/').collect();
    rules
        .self_prefixes()
        .iter()
        .any(|prefix| segs.len() >= prefix.len() && segs.iter().zip(prefix).all(|(s, p)| *s == p))
}

/// Whether one of `patterns` covers `collection` for a library, under
/// the clax's own db rules `rules` (section 3.2): a pattern
/// [`CollectionPattern::matches`] it, and it is not [`private`].
/// `Rules::default()` stands for a clax that declares no rules, which
/// leaves `data/users` alone private.
#[must_use]
pub fn covered(patterns: &[CollectionPattern], collection: &str, rules: &Rules) -> bool {
    !private(collection, rules) && patterns.iter().any(|p| p.matches(collection))
}
