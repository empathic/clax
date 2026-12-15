//! The rules of a pack's text, paths and names (Pack API reference,
//! sections 1.2 and 1.3).

use crate::refusal::{Code, Fail, Place, Step};
use clax_surface::json::quoted;

/// The longest segment of a path in a pack, and the longest name of a
/// pack, in bytes: a pack's name in `packs`
/// ([`clax_core::manifest::MAX_PACK_NAME_BYTES`]), which is its surface's
/// name (`clax_surface::Limits::name_bytes`). A path segment borrows it
/// with no bound of Clax's own for a file's path segment to borrow.
pub const NAME_BYTES: usize = clax_core::manifest::MAX_PACK_NAME_BYTES;
/// The most segments of a path below a pack's directory. No bound of
/// Clax's governs a file path's depth (a version's paths have none); this
/// one keeps a pack's layout, and the imports between its modules, to a
/// shape a reader can follow.
pub const PATH_SEGMENTS: usize = 8;

/// The line of the byte at `index` of `bytes`, from 1.
fn line_of(bytes: &[u8], index: usize) -> usize {
    1 + bytes[..index].iter().filter(|&&b| b == b'\n').count()
}

/// The file's bytes as text, when they keep section 1.2's text rules:
/// UTF-8 with no byte-order mark, no carriage return and no control
/// character other than tab and line feed (`not_text`, step `B4`), and
/// no character [`clax_surface::hidden`] refuses (`hidden_character`,
/// `B5`). Each refusal names the line, and the byte or code point by its
/// code, never the character.
///
/// # Errors
/// The first rule the bytes break, in that order of the rules.
pub fn text(bytes: &[u8]) -> Result<&str, Fail> {
    let s = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => {
            let at = e.valid_up_to();
            return Err(Fail::new(
                Step::B4,
                Code::NotText,
                Place::Line(line_of(bytes, at)),
                format!(
                    "the file is not UTF-8: the byte 0x{:02x} does not start a character",
                    bytes[at]
                ),
            ));
        }
    };
    if s.starts_with('\u{feff}') {
        return Err(Fail::new(
            Step::B4,
            Code::NotText,
            Place::Line(1),
            "the file starts with a byte-order mark (U+FEFF): save it as UTF-8 without one",
        ));
    }
    if let Some((i, c)) = s
        .char_indices()
        .find(|&(_, c)| c.is_control() && c != '\t' && c != '\n')
    {
        let message = if c == '\r' {
            "the file holds a carriage return (U+000D): a pack's files end their lines with a line feed alone".to_string()
        } else {
            format!(
                "the file holds the control character U+{:04X}: only tab and line feed are taken",
                c as u32
            )
        };
        return Err(Fail::new(
            Step::B4,
            Code::NotText,
            Place::Line(line_of(bytes, i)),
            message,
        ));
    }
    if let Some((i, c)) = s.char_indices().find(|&(_, c)| refused_char(c)) {
        return Err(Fail::new(
            Step::B5,
            Code::HiddenCharacter,
            Place::Line(line_of(bytes, i)),
            format!(
                "the file holds U+{:04X}, {}: what a library runs must be what a reviewer sees",
                c as u32,
                what_it_does(c)
            ),
        ));
    }
    Ok(s)
}

/// The line and paragraph separators, U+2028 and U+2029: JavaScript ends
/// a line at each (a `//` comment ends there, and the code after it
/// runs), though an editor may show the line going on.
pub const LINE_SEPARATORS: &[char] = &['\u{2028}', '\u{2029}'];

/// Whether a pack's text refuses `c` as `hidden_character` (section 1.2):
/// [`clax_surface::hidden`] refuses it, or it is one of
/// [`LINE_SEPARATORS`].
fn refused_char(c: char) -> bool {
    clax_surface::hidden(c) || LINE_SEPARATORS.contains(&c)
}

/// What a refused character does, as a message says it.
pub(crate) fn what_it_does(c: char) -> &'static str {
    if LINE_SEPARATORS.contains(&c) {
        "a line separator, which ends a line in JavaScript though an editor may show none"
    } else {
        "a character that shows nothing or changes the direction of text"
    }
}

/// Whether `seg` is a segment of a path in a pack (section 1.2): ASCII
/// letters, digits, `_`, `-` and `.`, not starting with `.`, 1 to
/// [`NAME_BYTES`] bytes.
#[must_use]
pub fn segment_ok(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= NAME_BYTES
        && !seg.starts_with('.')
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// Whether `path`, below a pack's directory, keeps section 1.2's path
/// rules: each segment [`segment_ok`], at most [`PATH_SEGMENTS`] of them.
#[must_use]
pub fn path_ok(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    segs.len() <= PATH_SEGMENTS && segs.iter().all(|s| segment_ok(s))
}

/// The grammar of a pack's name, as a message names it (section 1.3).
pub const PACK_NAME_GRAMMAR: &str =
    "a pack's name is one lowercase word, `^[a-z][a-z0-9]*$`, at most 64 bytes";

/// Whether `name` keeps the grammar of a pack's name (section 1.3). A
/// pack's name is held to its other rules (a reserved name) where its
/// surface is read.
#[must_use]
pub fn name_ok(name: &str) -> bool {
    clax_core::manifest::is_pack_name(name)
}

/// Why `name` is not a pack's name, as a refusal's message says it.
pub(crate) fn bad_name(name: &str) -> String {
    format!("`{}` is not a name: {PACK_NAME_GRAMMAR}", quoted(name))
}
