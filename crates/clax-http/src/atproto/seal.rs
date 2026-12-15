//! Sealing the flow state for a cookie: AES-256-GCM under a key derived
//! (HKDF-SHA-256) from the daemon token with a label of its own, so the
//! DPoP private key it carries is hidden as well as tamper-evident, and a
//! new daemon token makes every sealed flow unreadable.

use super::AtprotoError;
use clax_core::secret::{base64url, random_bytes};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, Salt};

/// What a sealed value starts with; another prefix is not one of these.
const PREFIX: &str = "v1.";
/// The additional data every seal authenticates.
const AAD: &[u8] = b"clax atproto flow v1";

fn key(token: &str) -> Result<LessSafeKey, AtprotoError> {
    let prk = Salt::new(HKDF_SHA256, b"clax atproto flow").extract(token.as_bytes());
    let info = [b"clax atproto flow seal v1".as_slice()];
    let okm = prk
        .expand(&info, &AES_256_GCM)
        .map_err(|_| AtprotoError::FlowInvalid)?;
    Ok(LessSafeKey::new(UnboundKey::from(okm)))
}

/// `plain`, sealed under the daemon token `token`: `v1.` and the
/// base64url of a random nonce, the ciphertext and its tag.
pub(crate) fn seal(token: &str, plain: &[u8]) -> Result<String, AtprotoError> {
    let key = key(token)?;
    let nonce = random_bytes::<NONCE_LEN>();
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(AAD),
        &mut buf,
    )
    .map_err(|_| AtprotoError::FlowInvalid)?;
    let mut out = nonce.to_vec();
    out.extend_from_slice(&buf);
    Ok(format!("{PREFIX}{}", base64url(&out)))
}

/// What [`seal`] sealed under `token`; [`AtprotoError::FlowInvalid`] for
/// anything else.
pub(crate) fn open(token: &str, sealed: &str) -> Result<Vec<u8>, AtprotoError> {
    use base64::Engine as _;
    let body = sealed
        .strip_prefix(PREFIX)
        .ok_or(AtprotoError::FlowInvalid)?;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(body)
        .map_err(|_| AtprotoError::FlowInvalid)?;
    if raw.len() < NONCE_LEN {
        return Err(AtprotoError::FlowInvalid);
    }
    let (nonce, ct) = raw.split_at(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| AtprotoError::FlowInvalid)?;
    let mut buf = ct.to_vec();
    let plain = key(token)?
        .open_in_place(nonce, Aad::from(AAD), &mut buf)
        .map_err(|_| AtprotoError::FlowInvalid)?;
    Ok(plain.to_vec())
}
