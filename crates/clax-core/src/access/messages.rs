//! What a clax's shell object and its app object say to each other (the
//! access design of 2026-12-17, rules 3, 4, 7 and 11). Plain values: how
//! they travel is the caller's. Each may be lost, delayed, repeated or
//! reordered, and each side takes them so that none of that changes what a
//! timely, single delivery would have.

use base64::Engine as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::VerifyingKey;

/// What a shell object tells its app object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToApp {
    /// Rules 3 and 4: the clax's generation, sent with every raise and again
    /// from the shell object's alarm until the app object has kept it
    /// ([`ToShell::GenerationKept`] at it or larger).
    Generation(Generation),
    /// Rule 3: the answer to the app object's own
    /// [`ToShell::AskGeneration`].
    GenerationAnswer(GenerationAnswer),
    /// Rule 7: a session ended; sent again from the shell object's alarm
    /// until [`ToShell::SessionEndedKept`].
    SessionEnded(EndedSession),
    /// Rule 11: the answer to [`ToShell::Renew`].
    Renewed(Renewed),
}

/// What an app object tells its shell object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToShell {
    /// Rule 4: the app object has kept this generation in storage (the
    /// largest it holds, which may be larger than the one it was sent).
    GenerationKept { generation: u64 },
    /// Rule 3: an app object with no generation in storage asks for the
    /// current one. Only the answer that echoes `nonce` is taken.
    AskGeneration { nonce: u64 },
    /// Rule 7: the app object has kept the session as ended, or it was
    /// already past the hard limit and needs no keeping.
    SessionEndedKept { session: String },
    /// Rule 11: renew `pass` by rule 5, asked when the app object held
    /// `generation` and the pass carried a smaller one.
    Renew { pass: String, generation: u64 },
}

/// A clax's generation, the open-to-the-world fact it set, and the shell
/// object's public key for passes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub generation: u64,
    /// Whether the site is open to the world at this generation (rule 3:
    /// the fact travels with the generation that set it).
    pub open: bool,
    pub shell_key: ShellKey,
}

/// The shell object's answer to [`ToShell::AskGeneration`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerationAnswer {
    /// The question's nonce, echoed.
    pub nonce: u64,
    #[serde(flatten)]
    pub current: Generation,
    /// Every session the shell object learned ended within the hard limit
    /// (rule 7).
    pub ended: Vec<EndedSession>,
}

/// A session that ended, and when the shell object learned it (Unix
/// seconds): the same time every time it is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedSession {
    pub session: String,
    pub learned_at: i64,
}

/// The shell object's answer to [`ToShell::Renew`]: the ask's pass and
/// generation, echoed, and the renewed pass, `None` when rule 5 refuses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renewed {
    pub pass: String,
    pub generation: u64,
    pub renewed: Option<String>,
}

/// An Ed25519 public key, as unpadded base64url of its 32 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellKey(pub [u8; 32]);

impl ShellKey {
    pub fn verifying_key(&self) -> VerifyingKey {
        VerifyingKey::from_bytes(self.0)
    }
}

impl From<VerifyingKey> for ShellKey {
    fn from(key: VerifyingKey) -> ShellKey {
        ShellKey(key.to_bytes())
    }
}

impl Serialize for ShellKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(self.0))
    }
}

impl<'de> Deserialize<'de> for ShellKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ShellKey, D::Error> {
        let s = String::deserialize(d)?;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(s)
            .map_err(serde::de::Error::custom)?;
        let key: [u8; 32] = bytes
            .try_into()
            .map_err(|_| serde::de::Error::custom("a shell key is 32 bytes"))?;
        Ok(ShellKey(key))
    }
}
