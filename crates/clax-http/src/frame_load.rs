//! The value that ties one load of a trusted-host frame to the page the
//! daemon served in it.
//!
//! The daemon writes a fresh value on the bridge tag of each page it serves
//! from [`crate::host::FRAME_PATH`] ([`FrameLoads::mint`]). The bridge takes
//! it off the tag and says it with every message, and a frame's messages
//! count in the shell only with the value confirmed for this load: the shell
//! asks `POST /api/artifacts/<id>/frame-load` ([`FrameLoads::holds`]) before
//! it welcomes the page.
//!
//! The value is a keyed hash over the artifact, version, file and expiry, so
//! the daemon keeps no list; the key is this process's own, made at start and
//! never written down.

use clax_core::secret::{base64url, constant_time_eq, hmac_sha256, random_bytes};

/// How long a value is good for: the shell asks as the page starts.
const GOOD_FOR_SECS: u64 = 600;

/// The key of this process's values.
pub struct FrameLoads {
    key: [u8; 32],
}

impl Default for FrameLoads {
    fn default() -> FrameLoads {
        FrameLoads {
            key: random_bytes(),
        }
    }
}

/// The time now, in seconds since 1970.
fn now_secs() -> u64 {
    clax_rt::wall::SystemTime::now()
        .duration_since(clax_rt::wall::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl FrameLoads {
    /// A fresh value for one load of `file` in version `n` of `aid`:
    /// letters, digits, `-`, `_` and `.`, so it needs no escaping.
    pub fn mint(&self, aid: &str, n: u32, file: &str) -> String {
        self.mint_at(aid, n, file, now_secs())
    }

    /// Whether `value` is one this process minted for `file` in version `n`
    /// of `aid`, and is still good.
    pub fn holds(&self, value: &str, aid: &str, n: u32, file: &str) -> bool {
        self.holds_at(value, aid, n, file, now_secs())
    }

    fn mint_at(&self, aid: &str, n: u32, file: &str, now: u64) -> String {
        let head = format!(
            "{}.{}",
            now + GOOD_FOR_SECS,
            base64url(&random_bytes::<16>())
        );
        let mac = self.mac(&head, aid, n, file);
        format!("{head}.{mac}")
    }

    fn holds_at(&self, value: &str, aid: &str, n: u32, file: &str, now: u64) -> bool {
        let Some((head, mac)) = value.rsplit_once('.') else {
            return false;
        };
        if !constant_time_eq(mac.as_bytes(), self.mac(head, aid, n, file).as_bytes()) {
            return false;
        }
        head.split_once('.')
            .and_then(|(until, _)| until.parse::<u64>().ok())
            .is_some_and(|until| now < until)
    }

    /// `file` comes last: it alone may hold any character.
    fn mac(&self, head: &str, aid: &str, n: u32, file: &str) -> String {
        base64url(&hmac_sha256(
            &self.key,
            format!("frame-load\0{head}\0{aid}\0{n}\0{file}").as_bytes(),
        ))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const AID: &str = "7q3k9mzx2b4t";

    #[test]
    fn a_value_holds_for_its_own_page_alone_and_is_fresh_each_time() {
        let f = FrameLoads::default();
        let v = f.mint_at(AID, 2, "index.html", 1000);
        assert_ne!(v, f.mint_at(AID, 2, "index.html", 1000));
        assert!(
            v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)),
            "{v}"
        );
        assert!(f.holds_at(&v, AID, 2, "index.html", 1000));
        assert!(!f.holds_at(&v, "8q3k9mzx2b4t", 2, "index.html", 1000));
        assert!(!f.holds_at(&v, AID, 3, "index.html", 1000));
        assert!(!f.holds_at(&v, AID, 2, "b.html", 1000));
        assert!(!FrameLoads::default().holds_at(&v, AID, 2, "index.html", 1000));
    }

    #[test]
    fn a_value_ends_and_its_end_cannot_be_moved() {
        let f = FrameLoads::default();
        let v = f.mint_at(AID, 2, "index.html", 1000);
        assert!(f.holds_at(&v, AID, 2, "index.html", 1000 + GOOD_FOR_SECS - 1));
        assert!(!f.holds_at(&v, AID, 2, "index.html", 1000 + GOOD_FOR_SECS));
        let later = v.replacen("1600.", "9999999999.", 1);
        assert_ne!(v, later);
        assert!(!f.holds_at(&later, AID, 2, "index.html", 1000));
        for bad in ["", ".", "..", "x", "1600.x", "1600.x.", "é.é.é"] {
            assert!(!f.holds_at(bad, AID, 2, "index.html", 1000), "{bad}");
        }
    }
}
