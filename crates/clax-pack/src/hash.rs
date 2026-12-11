//! The pack hash (Pack API reference, section 10).

use clax_core::audit::sha256_hex;
use std::collections::BTreeMap;
use std::fmt;

/// A pack's hash, and the listing it is the SHA-256 of.
///
/// [`pack_hash`] makes one from any files: a hash says nothing of whether
/// they are a valid pack ([`crate::ValidPack`] does).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackHash {
    /// The listing: a line for each pack this one depends on, then one
    /// for each file, in the format of `shasum -a 256`'s output.
    pub listing: String,
    /// The SHA-256 of the listing's bytes, in 64 lowercase hex digits.
    pub hex: String,
}

impl fmt::Display for PackHash {
    /// `sha256:<hex>`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", self.hex)
    }
}

/// The hash of a pack whose files are `files`, by path from the pack's
/// directory (`agents/groomer.json`), and which depends on `dependencies`,
/// each pack it names in `needs.packs` with that pack's own hash.
///
/// The listing is, first, for each dependency in the byte order of its
/// name, its hash in hex, two spaces, `@`, its name and a line feed; then,
/// for each file in the byte order of its path, the SHA-256 of its bytes
/// exactly as stored in hex, two spaces, its path and a line feed. The
/// files are hashed as they are: a pack is hashed only once its files
/// keep the text rules, so nothing in them is normalised.
#[must_use]
pub fn pack_hash(
    files: &BTreeMap<String, Vec<u8>>,
    dependencies: &BTreeMap<String, PackHash>,
) -> PackHash {
    let mut listing = String::new();
    for (name, hash) in dependencies {
        listing.push_str(&format!("{}  @{name}\n", hash.hex));
    }
    // A BTreeMap of Strings is in the byte order of its keys.
    for (path, bytes) in files {
        listing.push_str(&format!("{}  {path}\n", sha256_hex(bytes)));
    }
    let hex = sha256_hex(listing.as_bytes());
    PackHash { listing, hex }
}
