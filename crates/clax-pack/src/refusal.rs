//! What the checks refuse, and where (Pack API reference, section 11).

use std::fmt;

macro_rules! codes {
    ($($(#[$doc:meta])* $v:ident = $s:literal,)*) => {
        /// The stable code of a refusal (section 11): what a program reads
        /// to tell one refusal from another. Its text never changes.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        pub enum Code {
            $($(#[$doc])* $v,)*
        }

        impl Code {
            /// The code as section 11 writes it: `unknown_field`.
            #[must_use]
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Code::$v => $s,)*
                }
            }

            /// Every code, in the order of this list.
            pub const ALL: &'static [Code] = &[$(Code::$v,)*];
        }
    };
}

codes! {
    InvalidField = "invalid_field",
    DuplicateEntry = "duplicate_entry",
    InvalidName = "invalid_name",
    MissingPack = "missing_pack",
    UnlistedPack = "unlisted_pack",
    TooManyPacks = "too_many_packs",
    UnexpectedFile = "unexpected_file",
    MissingFile = "missing_file",
    TooLarge = "too_large",
    NotText = "not_text",
    HiddenCharacter = "hidden_character",
    InvalidJson = "invalid_json",
    MissingField = "missing_field",
    InvalidVersion = "invalid_version",
    /// The code of `clax_surface::wire`'s `CODE_UNSUPPORTED_VERSION`.
    UnsupportedVersion = "unsupported_version",
    UnknownField = "unknown_field",
    InvalidPath = "invalid_path",
    PrivatePath = "private_path",
    UnknownPack = "unknown_pack",
    DependencyCycle = "dependency_cycle",
    /// A chain of the packs' dependencies is longer than a run places
    /// ([`crate::PLACE_LEVELS`]).
    DependencyTooDeep = "dependency_too_deep",
    /// A pack's `needs.db` names collections, and `clax.json` declares
    /// no `db` capability.
    MissingCapability = "missing_capability",
    /// A pack it depends on is refused.
    DependencyRefused = "dependency_refused",
    UnknownOperation = "unknown_operation",
    NotLibraryOperation = "not_library_operation",
    /// The code of `clax_surface::wire`'s `CODE_INVALID_DEFINITION`.
    InvalidDefinition = "invalid_definition",
    /// The code of `clax_surface::wire`'s `CODE_NAME_MISMATCH`.
    NameMismatch = "name_mismatch",
    ReservedName = "reserved_name",
    PageListsWaits = "page_lists_waits",
    LibrarySyntax = "library_syntax",
    LibraryModule = "library_module",
    MissingExport = "missing_export",
    UnexpectedExport = "unexpected_export",
    LibraryContent = "library_content",
    InvalidPattern = "invalid_pattern",
    PatternMatchesNothing = "pattern_matches_nothing",
    InvalidReference = "invalid_reference",
    MissingReference = "missing_reference",
    TooManySkills = "too_many_skills",
    UnknownKind = "unknown_kind",
    TooManyAgents = "too_many_agents",
    ReservedField = "reserved_field",
    InvalidDocument = "invalid_document",
    InvalidArgs = "invalid_args",
    InvalidResult = "invalid_result",
    UndeclaredError = "undeclared_error",
    /// An eval names no agent of its pack (1.1).
    UnknownAgent = "unknown_agent",
    /// An eval's request is not a value of its agent's kind's request
    /// type (1.1).
    InvalidRequest = "invalid_request",
    /// An eval's page answer names an operation the open page does not
    /// answer (1.1).
    NotPageOperation = "not_page_operation",
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where in its file a refusal is.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Place {
    /// The file, or the directory, as a whole: a path that breaks the
    /// layout, a file over its size, a pack with too many skills.
    Whole,
    /// A line of the file, from 1: where a text rule is broken, or where
    /// the text stops being JSON.
    Line(usize),
    /// A value of a JSON file, as a JSON Pointer (RFC 6901) from the
    /// document: `/needs/db/read/2`, and the empty pointer for the
    /// document itself. It is never cut short; a character of a key that
    /// would not show is written as `\u{…}`.
    Pointer(String),
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Whole => Ok(()),
            Place::Line(n) => write!(f, "line {n}"),
            Place::Pointer(p) if p.is_empty() => f.write_str("the document"),
            Place::Pointer(p) => f.write_str(p),
        }
    }
}

/// The step of section 11 a check is made at: its row, `A1` to `I1`,
/// and `V1` to `V9` for a variant (11.1). Steps are ordered as the
/// tables list them, and a report lists its refusals in that order.
///
/// A step's code is its row's, but for two refusals the tables share a
/// step with: `invalid_json` for a `clax.json` that is not JSON (at
/// `A1`), and `hidden_character` for a skill's description or text, or
/// an agent's words, written inline (at `F4` and `G4`: section 5.4).
/// An empty file named by a reference is refused `invalid_field` at
/// `F9` or `G10`. An eval (1.1) shares `H5` with `duplicate_entry` and
/// `invalid_pattern`, and `H16` with `invalid_reference`,
/// `missing_reference` and `invalid_document` (section 11).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Step {
    A1,
    A2,
    A3,
    A4,
    A5,
    A6,
    B1,
    B2,
    B3,
    B4,
    B5,
    B6,
    C1,
    C2,
    C3,
    C4,
    C5,
    C6,
    C7,
    C8,
    C9,
    C10,
    C11,
    C12,
    C13,
    C14,
    C15,
    C16,
    C17,
    D1,
    D2,
    D3,
    E1,
    E2,
    E3,
    E4,
    E5,
    E6,
    E7,
    E8,
    E9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    G1,
    G2,
    G3,
    G4,
    G5,
    G6,
    G7,
    G8,
    G9,
    G10,
    G11,
    G12,
    H1,
    H2,
    H3,
    H4,
    H5,
    H6,
    H7,
    H8,
    H9,
    H10,
    H11,
    H12,
    H13,
    H14,
    H15,
    H16,
    I1,
    V1,
    V2,
    V3,
    V4,
    V5,
    V6,
    V7,
    V8,
    V9,
}

/// One refusal found in one file, before it is said where the file is.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Fail {
    pub step: Step,
    pub code: Code,
    pub at: Place,
    pub message: String,
}

impl Fail {
    pub(crate) fn new(step: Step, code: Code, at: Place, message: impl Into<String>) -> Fail {
        Fail {
            step,
            code,
            at,
            message: message.into(),
        }
    }

    /// The refusal, of the file `file`.
    #[must_use]
    pub fn of(self, file: impl Into<String>) -> Refusal {
        Refusal {
            step: self.step,
            code: self.code,
            file: file.into(),
            at: self.at,
            message: self.message,
        }
    }
}

impl fmt::Display for Fail {
    /// `invalid_field: /limits/max_steps: …`, the place left out for a
    /// whole file or document: the code first, as a store's
    /// invalid-argument message about a variant starts (section 6.4).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.at {
            Place::Whole => write!(f, "{}: {}", self.code, self.message),
            at => write!(f, "{}: {at}: {}", self.code, self.message),
        }
    }
}

/// One refusal: its code, the file it is in, from the clax's root
/// (`packs/board/agents/groomer.json`), where in the file, and what is
/// wrong, showing any value it quotes cut short and escaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The step of section 11 it was found at, which orders a report.
    pub step: Step,
    pub code: Code,
    /// The file or directory, from the clax's root: `clax.json`,
    /// `packs/board/pack.json`, `packs/board/skills` for a refusal of
    /// the pack's skills as a whole.
    pub file: String,
    pub at: Place,
    pub message: String,
}

impl fmt::Display for Refusal {
    /// `packs/board/pack.json: /needs/db/read/2: invalid_path: …`, the
    /// place left out for a whole file.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.at {
            Place::Whole => write!(f, "{}: {}: {}", self.file, self.code, self.message),
            at => write!(f, "{}: {at}: {}: {}", self.file, self.code, self.message),
        }
    }
}
