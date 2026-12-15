//! DPoP (RFC 9449) proofs: an ES256 key per sign-in flow, and the proof
//! JWT each request to the authorization server carries.

use super::AtprotoError;
use clax_core::secret::{base64url, random_bytes};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::json;
use url::Url;

/// A flow's DPoP key: a P-256 key pair, kept as its PKCS#8 document so
/// the flow state can carry it.
pub(crate) struct DpopKey {
    pkcs8: Vec<u8>,
    pair: EcdsaKeyPair,
}

fn key_error() -> AtprotoError {
    AtprotoError::FlowInvalid
}

impl DpopKey {
    /// A fresh key.
    pub(crate) fn generate() -> Result<DpopKey, AtprotoError> {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| key_error())?;
        DpopKey::from_pkcs8(doc.as_ref())
    }

    /// The key whose PKCS#8 document is `pkcs8`.
    pub(crate) fn from_pkcs8(pkcs8: &[u8]) -> Result<DpopKey, AtprotoError> {
        let pair = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8,
            &SystemRandom::new(),
        )
        .map_err(|_| key_error())?;
        Ok(DpopKey {
            pkcs8: pkcs8.to_vec(),
            pair,
        })
    }

    pub(crate) fn pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// The public key as a JWK (`kty` `EC`, `crv` `P-256`, `x`, `y`).
    pub(crate) fn jwk(&self) -> serde_json::Value {
        // An uncompressed point: 0x04, then x and y, 32 bytes each.
        let p = self.pair.public_key().as_ref();
        json!({
            "kty": "EC",
            "crv": "P-256",
            "x": base64url(&p[1..33]),
            "y": base64url(&p[33..65]),
        })
    }

    /// A proof for a `htm` request to `htu` (its query and fragment
    /// dropped) at `iat` (Unix seconds), with the server's `nonce` when it
    /// gave one, and a fresh random `jti`.
    pub(crate) fn proof(
        &self,
        htm: &str,
        htu: &Url,
        iat: i64,
        nonce: Option<&str>,
    ) -> Result<String, AtprotoError> {
        let mut htu = htu.clone();
        htu.set_query(None);
        htu.set_fragment(None);
        let header = json!({"typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk()});
        let mut claims = json!({
            "jti": base64url(&random_bytes::<16>()),
            "htm": htm,
            "htu": htu.as_str(),
            "iat": iat,
        });
        if let Some(n) = nonce {
            claims["nonce"] = json!(n);
        }
        let input = format!(
            "{}.{}",
            base64url(header.to_string().as_bytes()),
            base64url(claims.to_string().as_bytes())
        );
        let sig = self
            .pair
            .sign(&SystemRandom::new(), input.as_bytes())
            .map_err(|_| key_error())?;
        Ok(format!("{input}.{}", base64url(sig.as_ref())))
    }
}
