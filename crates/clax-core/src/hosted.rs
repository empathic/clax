//! The hosted Clax instances this machine is signed in to, for the clients
//! that reach one directly: the MCP shim, the hooks and `clax feedback
//! follow`.
//!
//! A sign-in is the agent token a hosted Clax's device sign-in handed this
//! machine, kept in `<home>/hosted/<host>/signin.json` (0600, its
//! directory 0700). `clax serve` writes it when one of its remotes
//! connects and takes in one it does not hold yet, so a person signs in to
//! a hosted Clax once, whichever side asked. The agent sessions a client
//! registers there keep their credentials beside it, in
//! `<home>/hosted/<host>/sessions/` ([`SessionFiles`]).
//!
//! Tokens are [`Secret`]s: nothing here prints or logs one.

use crate::Home;
use crate::remote::{Remote, SessionFiles, write_private};
use crate::secret::Secret;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The public Clax a person signs in to with no connection request: the
/// origin the shell's Publish button uses.
pub const PUBLIC_ORIGIN: &str = "https://clax.dev";

/// A hosted Clax's routes a machine calls with no credential: starting a
/// device sign-in, and polling it for its token.
pub const DEVICE_CODE_PATH: &str = "/api/hosted/device/code";
pub const DEVICE_TOKEN_PATH: &str = "/api/hosted/device/token";

/// A hosted Clax's route where an agent token revokes itself (`DELETE`).
pub const SELF_REVOKE_PATH: &str = "/api/hosted/agent-token";

const FILE_VERSION: u32 = 1;

/// This machine's sign-in to one hosted Clax.
#[derive(Clone)]
pub struct SignIn {
    /// The hosted Clax's origin ([`crate::config::hosted_origin`]).
    pub origin: String,
    /// The agent token (`cxa_…`): `Authorization: Bearer`.
    pub token: Secret,
    /// The token's ID there (what its People page lists).
    pub grant_id: String,
    /// Whose agent this machine is there.
    pub person_id: Option<String>,
    pub person_name: Option<String>,
    /// RFC 3339.
    pub signed_in_at: String,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("origin", &self.origin)
            .field("person_name", &self.person_name)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    origin: String,
    token: String,
    #[serde(default)]
    grant_id: String,
    #[serde(default)]
    person_id: Option<String>,
    #[serde(default)]
    person_name: Option<String>,
    #[serde(default)]
    signed_in_at: String,
}

/// The directory name of `origin` under `<home>/hosted/`: its host, with
/// `_<port>` when it names one, in `[a-z0-9._-]`. `None` when `origin` is
/// not a hosted Clax's origin.
fn dir_name(origin: &str) -> Option<String> {
    let origin = crate::config::hosted_origin(origin)?;
    let u = url::Url::parse(&origin).ok()?;
    let mut name: String = u
        .host_str()?
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '.' | '-') => c,
            _ => '_',
        })
        .collect();
    if let Some(p) = u.port() {
        name.push_str(&format!("_{p}"));
    }
    (!name.is_empty() && !name.starts_with('.')).then_some(name)
}

/// `<home>/hosted/<host>/`, for the hosted Clax at `origin`.
fn dir(home: &Home, origin: &str) -> Option<PathBuf> {
    Some(home.hosted_dir().join(dir_name(origin)?))
}

fn read(path: &std::path::Path) -> Option<SignIn> {
    let s: Stored = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let origin = crate::config::hosted_origin(&s.origin)?;
    (s.version == FILE_VERSION && !s.token.is_empty()).then_some(SignIn {
        origin,
        token: Secret::new(s.token),
        grant_id: s.grant_id,
        person_id: s.person_id,
        person_name: s.person_name,
        signed_in_at: s.signed_in_at,
    })
}

impl SignIn {
    /// This machine's sign-in to the hosted Clax at `origin`; `None` when
    /// there is none, or its file cannot be read.
    pub fn load(home: &Home, origin: &str) -> Option<SignIn> {
        let origin = crate::config::hosted_origin(origin)?;
        read(&dir(home, &origin)?.join("signin.json")).filter(|s| s.origin == origin)
    }

    /// Every sign-in of `home`, by origin.
    pub fn all(home: &Home) -> Vec<SignIn> {
        let Ok(entries) = std::fs::read_dir(home.hosted_dir()) else {
            return Vec::new();
        };
        let mut out: Vec<SignIn> = entries
            .flatten()
            .filter_map(|e| read(&e.path().join("signin.json")))
            .filter(|s| dir(home, &s.origin).is_some_and(|d| d.join("signin.json").exists()))
            .collect();
        out.sort_by(|a, b| a.origin.cmp(&b.origin));
        out.dedup_by(|a, b| a.origin == b.origin);
        out
    }

    /// The sign-in to the hosted Clax `url` is on: one whose origin is the
    /// URL's, or whose host the URL's is under, on the same scheme and
    /// port.
    pub fn of_url(home: &Home, url: &str) -> Option<SignIn> {
        let u = url::Url::parse(url.trim()).ok()?;
        SignIn::all(home)
            .into_iter()
            .find(|s| on_origin(&u, &s.origin))
    }

    /// Writes the sign-in, replacing the one to its origin.
    ///
    /// # Errors
    /// The I/O error; `InvalidInput` for an origin that is not a hosted
    /// Clax's.
    pub fn save(&self, home: &Home) -> std::io::Result<()> {
        let dir = dir(home, &self.origin).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("'{}' is not a hosted Clax's origin", self.origin),
            )
        })?;
        let mut bytes = serde_json::to_vec_pretty(&Stored {
            version: FILE_VERSION,
            origin: self.origin.clone(),
            token: self.token.expose().to_string(),
            grant_id: self.grant_id.clone(),
            person_id: self.person_id.clone(),
            person_name: self.person_name.clone(),
            signed_in_at: self.signed_in_at.clone(),
        })
        .expect("a sign-in serializes");
        bytes.push(b'\n');
        private_dir(&home.hosted_dir())?;
        write_private(&dir.join("signin.json"), &bytes)
    }

    /// Forgets the sign-in to `origin`, with its sessions' credentials;
    /// whether there was one.
    pub fn remove(home: &Home, origin: &str) -> bool {
        let Some(dir) = dir(home, origin) else {
            return false;
        };
        let had = std::fs::remove_file(dir.join("signin.json")).is_ok();
        let _ = std::fs::remove_dir_all(&dir);
        had
    }

    /// The hosted Clax as the clients reach it, with the credential files
    /// of the sessions registered there.
    pub fn remote(&self, home: &Home) -> Remote {
        Remote::hosted(
            &self.origin,
            self.token.clone(),
            self.person_name.clone(),
            sessions(home, &self.origin),
        )
    }
}

/// The credential files of the agent sessions registered with the hosted
/// Clax at `origin`.
pub fn sessions(home: &Home, origin: &str) -> SessionFiles {
    SessionFiles::at(
        dir(home, origin)
            .unwrap_or_else(|| home.hosted_dir().join("_"))
            .join("sessions"),
    )
}

/// Whether `u` is on the hosted Clax at `origin`: its origin, or a host
/// under its host on the same scheme and port.
fn on_origin(u: &url::Url, origin: &str) -> bool {
    let Ok(o) = url::Url::parse(origin) else {
        return false;
    };
    if u.scheme() != o.scheme() || u.port_or_known_default() != o.port_or_known_default() {
        return false;
    }
    match (u.host(), o.host()) {
        (Some(url::Host::Domain(h)), Some(url::Host::Domain(d))) => {
            let (h, d) = (
                h.trim_end_matches('.').to_ascii_lowercase(),
                d.trim_end_matches('.').to_ascii_lowercase(),
            );
            h == d || h.strip_suffix(&d).is_some_and(|sub| sub.ends_with('.'))
        }
        (Some(h), Some(d)) => h == d,
        _ => false,
    }
}

/// Makes `dir` 0700, or sets it so.
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(dir)?.permissions().mode() & 0o777 != 0o700 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// What a client says when the hosted Clax at `origin` refuses this
/// machine's agent token (401 `invalid_token`): the sign-in was revoked
/// there.
pub fn signed_out_message(origin: &str) -> String {
    format!(
        "this machine was signed out of {origin}: sign in again with `clax remote add {origin}`"
    )
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn home() -> (tempfile::TempDir, Home) {
        let d = tempfile::tempdir().unwrap();
        let h = Home::at(d.path().join("ax"));
        (d, h)
    }

    fn sign_in(origin: &str) -> SignIn {
        SignIn {
            origin: origin.into(),
            token: Secret::new("cxa_token".into()),
            grant_id: "g1".into(),
            person_id: Some("pub1".into()),
            person_name: Some("Sam".into()),
            signed_in_at: "2026-12-01T10:00:00Z".into(),
        }
    }

    #[cfg(unix)]
    fn mode_of(p: &std::path::Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_sign_in_round_trips_in_a_private_file_per_origin() {
        let (_d, home) = home();
        assert!(SignIn::all(&home).is_empty());
        sign_in("https://clax.dev").save(&home).unwrap();
        sign_in("http://localhost:8788").save(&home).unwrap();
        let file = home.hosted_dir().join("clax.dev/signin.json");
        #[cfg(unix)]
        {
            assert_eq!(mode_of(&file), 0o600);
            assert_eq!(mode_of(&home.hosted_dir()), 0o700);
        }
        assert!(
            home.hosted_dir()
                .join("localhost_8788/signin.json")
                .exists()
        );
        let s = SignIn::load(&home, "https://clax.dev/").unwrap();
        assert_eq!(s.token.expose(), "cxa_token");
        assert_eq!(s.person_name.as_deref(), Some("Sam"));
        assert!(!format!("{s:?}").contains("cxa_"));
        let origins: Vec<String> = SignIn::all(&home).into_iter().map(|s| s.origin).collect();
        assert_eq!(origins, ["http://localhost:8788", "https://clax.dev"]);
        assert!(SignIn::remove(&home, "https://clax.dev"));
        assert!(SignIn::load(&home, "https://clax.dev").is_none());
        assert!(!SignIn::remove(&home, "https://clax.dev"));
        assert!(!file.exists());
    }

    #[test]
    fn a_file_for_another_origin_or_without_a_token_is_no_sign_in() {
        let (_d, home) = home();
        // The same host under another scheme shares a directory, not a
        // sign-in.
        sign_in("http://localhost:8788").save(&home).unwrap();
        assert!(SignIn::load(&home, "https://localhost:8788").is_none());
        let mut empty = sign_in("https://clax.dev");
        empty.token = Secret::new(String::new());
        empty.save(&home).unwrap();
        assert!(SignIn::load(&home, "https://clax.dev").is_none());
        assert!(sign_in("http://clax.dev").save(&home).is_err());
        assert!(sign_in("https://clax.dev/a/x").save(&home).is_err());
    }

    #[test]
    fn a_url_is_on_the_hosted_clax_of_its_origin_or_a_host_under_it() {
        let (_d, home) = home();
        sign_in("https://clax.dev").save(&home).unwrap();
        let on = |u: &str| SignIn::of_url(&home, u).map(|s| s.origin);
        let dev = Some("https://clax.dev".to_string());
        assert_eq!(on("https://clax.dev/a/7q3k9mzx2b4t"), dev);
        assert_eq!(on(" https://CLAX.dev/a/7q3k9mzx2b4t/v/2 "), dev);
        assert_eq!(on("https://7q3k9mzx2b4t.clax.dev/"), dev);
        for other in [
            "http://clax.dev/a/7q3k9mzx2b4t",
            "https://clax.dev:8443/a/7q3k9mzx2b4t",
            "https://evilclax.dev/a/7q3k9mzx2b4t",
            "https://clax.dev.example/a/7q3k9mzx2b4t",
            "http://localhost:7480/a/7q3k9mzx2b4t",
            "7q3k9mzx2b4t",
        ] {
            assert_eq!(on(other), None, "{other}");
        }
    }

    #[test]
    fn a_sign_in_is_a_remote_that_bears_its_token_unsigned() {
        let (_d, home) = home();
        let r = sign_in("https://clax.dev").remote(&home);
        assert!(r.is_hosted());
        assert_eq!(r.config.url, "https://clax.dev");
        assert_eq!(r.grant().authorization().unwrap(), "Bearer cxa_token");
        assert_eq!(
            r.sessions.dir(),
            home.hosted_dir().join("clax.dev/sessions")
        );
        assert!(!format!("{r:?}").contains("cxa_"));
    }
}
