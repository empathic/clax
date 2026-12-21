//! Shared Spaces: groups of people and artifacts whose members (and their
//! agents) automatically share every artifact placed in the space at their
//! space role. The rules here need no database; the store keeps the spaces
//! (`clax_store::spaces`).

use crate::error::{CoreError, Result};
use serde::{Deserialize, Serialize};

/// The prefix of a space ID.
pub const ID_PREFIX: &str = "sp_";
/// Random characters after [`ID_PREFIX`].
const ID_CHARS: usize = 10;

/// The longest space name, in characters, after trimming.
pub const MAX_NAME_CHARS: usize = 80;

/// The longest space description, in characters, after trimming.
pub const MAX_DESCRIPTION_CHARS: usize = 300;

/// The most spaces one Clax keeps.
pub const MAX_SPACES: usize = 500;

/// The most members one space holds.
pub const MAX_MEMBERS_PER_SPACE: usize = 200;

/// The most artifacts one space holds.
pub const MAX_ARTIFACTS_PER_SPACE: usize = 2_000;

/// A new space ID: `sp_` and ten lowercase Crockford base32 characters.
pub fn new_id() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 8];
    rand::rng().fill_bytes(&mut bytes);
    let mut n = u64::from_le_bytes(bytes);
    let mut out = String::with_capacity(ID_PREFIX.len() + ID_CHARS);
    out.push_str(ID_PREFIX);
    for _ in 0..ID_CHARS {
        out.push(crate::ids::ALPHABET[(n & 31) as usize] as char);
        n >>= 5;
    }
    out
}

/// Whether `s` has the shape of a space ID ([`new_id`]).
pub fn is_id(s: &str) -> bool {
    s.strip_prefix(ID_PREFIX).is_some_and(|rest| {
        rest.len() == ID_CHARS && rest.bytes().all(|b| crate::ids::ALPHABET.contains(&b))
    })
}

/// `raw` as a space name: trimmed, 1 to [`MAX_NAME_CHARS`] characters, with
/// no control or hidden format character.
///
/// # Errors
/// `invalid_space` naming what is wrong.
pub fn check_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(CoreError::invalid(
            "invalid_space",
            "a space name is not blank",
        ));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(CoreError::invalid(
            "invalid_space",
            format!("a space name is at most {MAX_NAME_CHARS} characters"),
        ));
    }
    if name
        .chars()
        .any(|c| c.is_control() || crate::text::is_hidden_char(c))
    {
        return Err(CoreError::invalid(
            "invalid_space",
            "a space name holds no control or hidden format character",
        ));
    }
    Ok(name.to_string())
}

/// `raw` as a space description: trimmed, at most [`MAX_DESCRIPTION_CHARS`]
/// characters, with no control or hidden format character; blank is empty.
///
/// # Errors
/// `invalid_space` naming what is wrong.
pub fn check_description(raw: &str) -> Result<String> {
    let d = raw.trim();
    if d.is_empty() {
        return Ok(String::new());
    }
    if d.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(CoreError::invalid(
            "invalid_space",
            format!("a space description is at most {MAX_DESCRIPTION_CHARS} characters"),
        ));
    }
    if d.chars()
        .any(|c| c.is_control() || crate::text::is_hidden_char(c))
    {
        return Err(CoreError::invalid(
            "invalid_space",
            "a space description holds no control or hidden format character",
        ));
    }
    Ok(d.to_string())
}

/// A space's metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Public ID of the creator; `None` for the owner.
    pub created_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One member of a space, as served by the spaces API.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceMember {
    /// Public ID of the member, or `"owner"` when the owner has no viewer row yet.
    pub person_id: String,
    pub is_owner: bool,
    pub display_name: Option<String>,
    pub github_login: Option<String>,
    pub access: String,
    pub added_by: Option<String>,
    pub created_at: String,
}

/// One space in a caller's space listing (`GET /api/spaces`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: String,
    pub member_count: u64,
    pub artifact_count: u64,
    pub created_by: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn ids_have_their_shape_and_differ() {
        let a = new_id();
        assert!(is_id(&a), "{a}");
        assert_ne!(a, new_id());
        assert!(!is_id("sp_short"));
        assert!(!is_id("t_0123456789"));
        assert!(!is_id("sp_012345678l")); // 'l' is not in Crockford base32
    }

    #[test]
    fn names_are_trimmed_bounded_and_plain() {
        assert_eq!(check_name("  Team Design  ").unwrap(), "Team Design");
        assert_eq!(
            check_name(&"x".repeat(MAX_NAME_CHARS)).unwrap().len(),
            MAX_NAME_CHARS
        );
        assert!(check_name(&"é".repeat(MAX_NAME_CHARS)).is_ok());
        for bad in ["", "   ", "a\nb", "a\tb", "a\u{200b}b", "a\u{202e}b"] {
            let e = check_name(bad).unwrap_err();
            assert!(
                matches!(
                    e,
                    CoreError::Invalid {
                        code: "invalid_space",
                        ..
                    }
                ),
                "{bad:?}: {e}"
            );
        }
        assert!(check_name(&"x".repeat(MAX_NAME_CHARS + 1)).is_err());
    }

    #[test]
    fn descriptions_are_optional_trimmed_and_plain() {
        assert_eq!(check_description("   ").unwrap(), "");
        assert_eq!(check_description("  Notes  ").unwrap(), "Notes");
        assert_eq!(
            check_description(&"d".repeat(MAX_DESCRIPTION_CHARS))
                .unwrap()
                .len(),
            MAX_DESCRIPTION_CHARS
        );
        assert!(check_description(&"d".repeat(MAX_DESCRIPTION_CHARS + 1)).is_err());
        assert!(check_description("line1\nline2").is_err());
        assert!(check_description("zero\u{200b}width").is_err());
    }
}
