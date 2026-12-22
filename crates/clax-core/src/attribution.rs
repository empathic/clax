//! Who a write is attributed to (docs/contract.md "Attribution"). Every
//! write that records an author names it explicitly: the owner as
//! [`OWNER`](crate::visibility::OWNER), a person by public ID. A write
//! with no author is refused (`author_required`), and nothing becomes the
//! owner's because a field was left empty.
//!
//! Rows written before this rule may hold no author (a NULL person):
//! viewers are shown such a row's author as unknown ([`Shown::Unknown`]),
//! never as the owner.

use crate::error::{CoreError, Result};
use crate::visibility::OWNER;

/// The author a write names: the owner, or a person by public ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Attribution {
    Owner,
    Person(String),
}

impl Attribution {
    /// The author a stored token names: [`OWNER`] the owner, anything else
    /// a public ID.
    #[must_use]
    pub fn of_token(token: &str) -> Attribution {
        if token == OWNER {
            Attribution::Owner
        } else {
            Attribution::Person(token.to_string())
        }
    }

    /// The author a person value from a caller names, where the caller's
    /// own convention is `None` for the owner (a grant of the owner's row,
    /// the owner's agents, a ClaxBot run for [`OWNER`]): said here once,
    /// explicitly, so the stored row names the owner.
    #[must_use]
    pub fn of_person(person: Option<&str>) -> Attribution {
        match person {
            None => Attribution::Owner,
            Some(p) => Attribution::of_token(p),
        }
    }

    /// How a store column holds it: [`OWNER`] or the public ID.
    #[must_use]
    pub fn token(&self) -> &str {
        match self {
            Attribution::Owner => OWNER,
            Attribution::Person(p) => p,
        }
    }

    /// The person value of the older convention (`None` the owner), for
    /// the rights and reach checks that still take it.
    #[must_use]
    pub fn person(&self) -> Option<&str> {
        match self {
            Attribution::Owner => None,
            Attribution::Person(p) => Some(p),
        }
    }
}

/// The author a write must name: `author`, or 400 `author_required`.
///
/// # Errors
/// `author_required` when `author` is `None`.
pub fn required(author: Option<&Attribution>, what: &str) -> Result<Attribution> {
    author.cloned().ok_or_else(|| {
        CoreError::invalid(
            "author_required",
            format!("{what} names no author: every write names the person it is for"),
        )
    })
}

/// The author a stored row shows its viewers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Shown {
    Owner,
    Person(String),
    /// A row written before authors were required, with none recorded.
    Unknown,
}

impl Shown {
    /// The author a stored person column shows: NULL unknown, [`OWNER`]
    /// the owner, anything else a public ID.
    #[must_use]
    pub fn of_column(column: Option<&str>) -> Shown {
        match column {
            None => Shown::Unknown,
            Some(OWNER) => Shown::Owner,
            Some(p) => Shown::Person(p.to_string()),
        }
    }
}

/// Whether a stored person column names the owner for the rights and
/// reach checks: [`OWNER`], or NULL on a row from before authors were
/// required (such a row was the owner's to administer, and stays so; how
/// it is shown is [`Shown::Unknown`]).
#[must_use]
pub fn owner_for_rights(column: Option<&str>) -> bool {
    matches!(column, None | Some(OWNER))
}

/// A stored person column as the rights checks' person value: `None` for
/// the owner ([`owner_for_rights`]), else the public ID.
#[must_use]
pub fn rights_person(column: Option<&str>) -> Option<&str> {
    if owner_for_rights(column) {
        None
    } else {
        column
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn a_write_names_its_author_and_a_row_without_one_shows_unknown() {
        assert_eq!(Attribution::of_person(None).token(), OWNER);
        assert_eq!(Attribution::of_person(Some("u_1")).token(), "u_1");
        assert_eq!(Attribution::of_person(Some(OWNER)), Attribution::Owner);
        assert!(matches!(
            required(None, "a publish"),
            Err(CoreError::Invalid {
                code: "author_required",
                ..
            })
        ));
        assert_eq!(Shown::of_column(None), Shown::Unknown);
        assert_eq!(Shown::of_column(Some(OWNER)), Shown::Owner);
        assert_eq!(Shown::of_column(Some("u_1")), Shown::Person("u_1".into()));
        assert!(owner_for_rights(None) && owner_for_rights(Some(OWNER)));
        assert_eq!(rights_person(Some(OWNER)), None);
        assert_eq!(rights_person(Some("u_1")), Some("u_1"));
    }
}
