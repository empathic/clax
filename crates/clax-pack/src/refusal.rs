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
    /// A pack holds more modules than [`crate::Settings::modules`].
    TooManyModules = "too_many_modules",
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
    /// A chain of the packs' dependencies passes through more packs than
    /// one call may ([`crate::MAX_CHAIN`]).
    DependencyTooDeep = "dependency_too_deep",
    UnknownOperation = "unknown_operation",
    /// A pack's `needs.db` names collections, and `clax.json` declares
    /// no `db` capability.
    MissingCapability = "missing_capability",
    /// A pack it depends on is refused.
    DependencyRefused = "dependency_refused",
    ReservedName = "reserved_name",
    /// The code of `clax_surface::wire`'s `CODE_INVALID_DEFINITION`.
    InvalidDefinition = "invalid_definition",
    /// The code of `clax_surface::wire`'s `CODE_NAME_MISMATCH`.
    NameMismatch = "name_mismatch",
    LibraryContent = "library_content",
    LibrarySyntax = "library_syntax",
    LibraryModule = "library_module",
    /// `import(…)`: a module loads nothing at run time.
    DynamicImport = "dynamic_import",
    /// `import.meta`: a module has no address of its own.
    ImportMeta = "import_meta",
    /// An import whose specifier is a URL (`https:`, `node:`, `data:`,
    /// `//host/…`).
    ImportUrl = "import_url",
    /// An import whose specifier is bare (`lodash`, `util.js`): neither
    /// `./` nor `../` starts it.
    ImportBare = "import_bare",
    /// An import that resolves outside its pack's directory.
    ImportOutside = "import_outside",
    /// An import that names no module of its pack.
    MissingModule = "missing_module",
    /// An import of a name its module does not export.
    UnknownImport = "unknown_import",
    /// Modules of a pack that import each other in a cycle.
    ModuleCycle = "module_cycle",
    /// A module `lib.js` does not import, directly or through others.
    UnusedModule = "unused_module",
    MissingExport = "missing_export",
    UnexpectedExport = "unexpected_export",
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
    /// layout, a file over its size, a pack with too many modules.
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

/// The step of section 11 a check is made at: its row, `A1` to `E10`.
/// Steps are ordered as the tables list them, and a report lists its
/// refusals in that order.
///
/// A step's code is its row's, but for the refusals the tables share a
/// step with: `invalid_json` for a `clax.json` that is not JSON (at
/// `A1`); `too_large` for a pack's modules over their bytes together (at
/// `B6`, beside `too_many_modules`); `dependency_too_deep` (at `C13`,
/// beside `dependency_cycle`); `too_large` for a module whose parse the
/// system cannot give a stack (at `E3`, beside `library_syntax`);
/// `dynamic_import` and `import_meta` (at `E4`, beside `library_module`);
/// and `import_bare`, `import_outside` and `missing_module` (at `E5`,
/// beside `import_url`).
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
    D1,
    D2,
    D3,
    D4,
    E1,
    E2,
    E3,
    E4,
    E5,
    E6,
    E7,
    E8,
    E9,
    E10,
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
    /// `invalid_field: /needs/db: …`, the place left out for a whole file
    /// or document: the code first.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.at {
            Place::Whole => write!(f, "{}: {}", self.code, self.message),
            at => write!(f, "{}: {at}: {}", self.code, self.message),
        }
    }
}

/// One refusal: its code, the file it is in, from the clax's root
/// (`packs/board/columns.js`), where in the file, and what is
/// wrong, showing any value it quotes cut short and escaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// The step of section 11 it was found at, which orders a report.
    pub step: Step,
    pub code: Code,
    /// The file or directory, from the clax's root: `clax.json`,
    /// `packs/board/pack.json`, `packs/board` for a refusal of the pack's
    /// modules as a whole.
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
