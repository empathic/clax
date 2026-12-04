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
//! The token is its origin's alone: a sign-in is found by the exact origin
//! (scheme, host and port) of a URL without credentials ([`SignIn::of_url`]),
//! an origin is `https`, or `http` on a loopback name
//! ([`crate::config::hosted_origin`]), and the clients send the token to
//! that origin and follow no redirect. A token the hosted Clax refused is
//! marked ([`refuse`]) and used no more, until a new sign-in replaces it.
//!
//! A client that signs in itself ([`PendingSignIn`]) keeps the device code
//! it waits on in `pending.json`, and when it last put the approval page
//! in front of the person in `asked.json` ([`held_off`]): an ask that was
//! denied, or never answered, holds further asks to that origin off for
//! [`HOLD_OFF_S`].
//!
//! Tokens and device codes are [`Secret`]s: nothing here prints or logs
//! one.

use crate::Home;
use crate::remote::{Remote, SessionFiles, write_private};
use crate::secret::Secret;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The public Clax a person signs in to with no connection request: the
/// origin the shell's Publish button uses.
pub const PUBLIC_ORIGIN: &str = "https://clax.dev";

/// A hosted Clax's routes a machine calls with no credential: starting a
/// device sign-in, and polling it for its token.
pub const DEVICE_CODE_PATH: &str = "/api/hosted/device/code";
pub const DEVICE_TOKEN_PATH: &str = "/api/hosted/device/token";

/// A hosted Clax's route where an agent token revokes itself (`DELETE`).
pub const SELF_REVOKE_PATH: &str = "/api/hosted/agent-token";

/// How long a sign-in a client started, which was denied or never
/// answered, holds further ones to its origin off, in seconds: as long as
/// a connection request's "Not now" (`clax_store::remote_requests`).
pub const HOLD_OFF_S: i64 = 24 * 3600;

/// The most of a device sign-in answer a client reads.
pub const MAX_DEVICE_ANSWER_BYTES: usize = 64 * 1024;

const FILE_VERSION: u32 = 1;
const SIGN_IN: &str = "signin.json";
const PENDING: &str = "pending.json";
const ASKED: &str = "asked.json";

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
    /// The hosted Clax refused the token: it is used no more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    refused: bool,
}

/// The directory name of `origin` under `<home>/hosted/`: its host, with
/// `_<port>` when it names one, and `_https` for `https` on a loopback host
/// (where `http` is the usual scheme), in `[a-z0-9._-]`; any other
/// character of the host is written `_x<hex>`, so no two origins share a
/// name. `None` when `origin` is not a hosted Clax's origin.
fn dir_name(origin: &str) -> Option<String> {
    use std::fmt::Write;
    let origin = crate::config::hosted_origin(origin)?;
    let u = url::Url::parse(&origin).ok()?;
    let mut name = String::new();
    for b in u.host_str()?.bytes() {
        match b.to_ascii_lowercase() {
            c @ (b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-') => name.push(c as char),
            c => {
                let _ = write!(name, "_x{c:02x}");
            }
        }
    }
    if let Some(p) = u.port() {
        let _ = write!(name, "_{p}");
    }
    let loopback = matches!(
        u.host(),
        Some(url::Host::Domain("localhost"))
            | Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
            | Some(url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST))
    );
    if loopback && u.scheme() == "https" {
        name.push_str("_https");
    }
    (!name.is_empty() && !name.starts_with('.')).then_some(name)
}

/// `<home>/hosted/<host>/`, for the hosted Clax at `origin`.
fn dir(home: &Home, origin: &str) -> Option<PathBuf> {
    Some(home.hosted_dir().join(dir_name(origin)?))
}

/// The sign-in file at `path` as stored, its origin normalized.
fn stored(path: &Path) -> Option<Stored> {
    let mut s: Stored = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    s.origin = crate::config::hosted_origin(&s.origin)?;
    (s.version == FILE_VERSION && !s.token.is_empty()).then_some(s)
}

fn sign_in_of(s: Stored) -> SignIn {
    SignIn {
        origin: s.origin,
        token: Secret::new(s.token),
        grant_id: s.grant_id,
        person_id: s.person_id,
        person_name: s.person_name,
        signed_in_at: s.signed_in_at,
    }
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(v).expect("a home file serializes");
    bytes.push(b'\n');
    write_private(path, &bytes)
}

impl SignIn {
    /// This machine's sign-in to the hosted Clax at `origin`; `None` when
    /// there is none, the hosted Clax refused its token, or its file
    /// cannot be read.
    pub fn load(home: &Home, origin: &str) -> Option<SignIn> {
        let origin = crate::config::hosted_origin(origin)?;
        stored(&dir(home, &origin)?.join(SIGN_IN))
            .filter(|s| s.origin == origin && !s.refused)
            .map(sign_in_of)
    }

    /// The token of the sign-in to `origin` that the hosted Clax refused.
    pub fn refused_token(home: &Home, origin: &str) -> Option<Secret> {
        let origin = crate::config::hosted_origin(origin)?;
        stored(&dir(home, &origin)?.join(SIGN_IN))
            .filter(|s| s.origin == origin && s.refused)
            .map(|s| Secret::new(s.token))
    }

    /// Every sign-in of `home` in use, by origin: each file that is in
    /// its own origin's directory.
    pub fn all(home: &Home) -> Vec<SignIn> {
        let Ok(entries) = std::fs::read_dir(home.hosted_dir()) else {
            return Vec::new();
        };
        let mut out: Vec<SignIn> = entries
            .flatten()
            .filter_map(|e| {
                let s = stored(&e.path().join(SIGN_IN)).filter(|s| !s.refused)?;
                (dir_name(&s.origin)?.as_str() == e.file_name().to_str()?).then(|| sign_in_of(s))
            })
            .collect();
        out.sort_by(|a, b| a.origin.cmp(&b.origin));
        out
    }

    /// The sign-in to the hosted Clax `url` is on: the one whose origin is
    /// exactly the URL's (scheme, host and port). A URL that carries
    /// credentials is on none.
    pub fn of_url(home: &Home, url: &str) -> Option<SignIn> {
        let u = url::Url::parse(url.trim()).ok()?;
        if !u.username().is_empty() || u.password().is_some() {
            return None;
        }
        SignIn::load(home, &u.origin().ascii_serialization())
    }

    /// Writes the sign-in, replacing the one to its origin.
    ///
    /// # Errors
    /// The I/O error; `InvalidInput` for an origin that is not a hosted
    /// Clax's.
    pub fn save(&self, home: &Home) -> std::io::Result<()> {
        let origin = crate::config::hosted_origin(&self.origin);
        let (Some(origin), Some(dir)) = (origin, dir(home, &self.origin)) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("'{}' is not a hosted Clax's origin", self.origin),
            ));
        };
        private_dir(&home.hosted_dir())?;
        write_json(
            &dir.join(SIGN_IN),
            &Stored {
                version: FILE_VERSION,
                origin,
                token: self.token.expose().to_string(),
                grant_id: self.grant_id.clone(),
                person_id: self.person_id.clone(),
                person_name: self.person_name.clone(),
                signed_in_at: self.signed_in_at.clone(),
                refused: false,
            },
        )
    }

    /// Forgets the sign-in to `origin`, with its sessions' credentials
    /// and the clips fetched from it; whether there was one.
    pub fn remove(home: &Home, origin: &str) -> bool {
        let Some(dir) = dir(home, origin) else {
            return false;
        };
        let had = std::fs::remove_file(dir.join(SIGN_IN)).is_ok();
        let _ = std::fs::remove_dir_all(dir.join("sessions"));
        let _ = std::fs::remove_dir_all(dir.join("remote-cache"));
        // Gone when nothing else is kept in it.
        let _ = std::fs::remove_dir(&dir);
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

/// Where the Stop hook of harness session `hsid` of `harness` remembers
/// what it blocked a stop with from the hosted Clax at `origin`; `None`
/// for an origin that is no hosted Clax's, or an ID that is no plain
/// file name.
pub fn stop_ledger(home: &Home, origin: &str, harness: &str, hsid: &str) -> Option<PathBuf> {
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() <= 128
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    (plain(harness) && plain(hsid) && !hsid.starts_with('.'))
        .then(|| dir(home, origin))
        .flatten()
        .map(|d| d.join("stops").join(format!("{harness}-{hsid}.json")))
}

/// Marks the sign-in `remote` was made from ([`SignIn::remote`]) refused:
/// the hosted Clax answered its token `invalid_token` (revoked there).
/// [`SignIn::load`] and [`SignIn::all`] give it no more, so no client
/// sends the token again; a new sign-in replaces it. A sign-in replaced
/// since, with another token, is left alone.
pub fn refuse(remote: &Remote) {
    if !remote.is_hosted() {
        return;
    }
    let Some(path) = remote.sessions.dir().parent().map(|d| d.join(SIGN_IN)) else {
        return;
    };
    let Some(mut s) = stored(&path) else { return };
    let same = crate::secret::constant_time_eq(
        s.token.as_bytes(),
        remote.config.access_token.expose().as_bytes(),
    );
    if same && s.origin == remote.config.url && !s.refused {
        s.refused = true;
        let _ = write_json(&path, &s);
    }
}

/// Makes `dir` 0700, or sets it so.
fn private_dir(dir: &Path) -> std::io::Result<()> {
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

/// What this machine calls itself on a hosted Clax's approval page: `Clax
/// on <host name>`, as the daemon's own sign-in names it.
pub fn machine_name() -> String {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let host = sysinfo::System::host_name();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let host: Option<String> = None;
    match host
        .map(|h| h.trim_end_matches(".local").to_string())
        .filter(|h| !h.is_empty())
    {
        Some(h) => format!("Clax on {h}"),
        None => "Clax on this machine".to_string(),
    }
}

/// A device sign-in to a hosted Clax that a client started and that still
/// waits for the person's approval there (`pending.json`), so a later call
/// keeps waiting on the same code and opens no second approval page.
#[derive(Clone)]
pub struct PendingSignIn {
    pub origin: String,
    pub device_code: Secret,
    /// The approval page, with its code: the person's to open, never an
    /// agent's to read.
    pub verification_url: String,
    /// RFC 3339: when the code stops working.
    pub expires_at: String,
    /// The seconds between polls the hosted Clax asked for.
    pub interval_s: u64,
    /// The sign-in asks the person to keep new artifacts there.
    pub ask_home: bool,
}

impl std::fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingSignIn")
            .field("origin", &self.origin)
            .field("expires_at", &self.expires_at)
            .field("ask_home", &self.ask_home)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct StoredPending {
    version: u32,
    origin: String,
    device_code: String,
    verification_url: String,
    expires_at: String,
    interval_s: u64,
    #[serde(default)]
    ask_home: bool,
}

impl PendingSignIn {
    /// The body of `POST` [`DEVICE_CODE_PATH`] for a machine named
    /// `client_name`; `ask_home` asks the person, on the approval page, to
    /// keep new artifacts there.
    pub fn request(client_name: &str, ask_home: bool) -> Value {
        let mut body = json!({"client_name": client_name});
        if ask_home {
            body["ask_home"] = json!(true);
        }
        body
    }

    /// The sign-in the hosted Clax at `origin` started with answer `v` to
    /// [`PendingSignIn::request`].
    ///
    /// # Errors
    /// A sentence, for an answer that names no device code, or an approval
    /// page that is not `origin`'s own.
    pub fn started(origin: &str, v: &Value, ask_home: bool) -> Result<PendingSignIn, String> {
        let field = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let page = field("verification_uri_complete");
        let own = url::Url::parse(&page)
            .is_ok_and(|u| u.origin().ascii_serialization() == origin && u.username().is_empty());
        if field("device_code").is_empty() || !own {
            return Err(format!("{origin} answered no device sign-in of its own"));
        }
        Ok(PendingSignIn {
            origin: origin.to_string(),
            device_code: Secret::new(field("device_code")),
            verification_url: page,
            expires_at: field("expires_at"),
            interval_s: v["interval"].as_u64().unwrap_or(5).clamp(1, 60),
            ask_home,
        })
    }

    /// The sign-in to `origin` that waits; `None` when there is none.
    pub fn load(home: &Home, origin: &str) -> Option<PendingSignIn> {
        let path = dir(home, origin)?.join(PENDING);
        let s: StoredPending = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let origin = crate::config::hosted_origin(origin)?;
        (s.version == FILE_VERSION && s.origin == origin).then_some(PendingSignIn {
            origin,
            device_code: Secret::new(s.device_code),
            verification_url: s.verification_url,
            expires_at: s.expires_at,
            interval_s: s.interval_s.clamp(1, 60),
            ask_home: s.ask_home,
        })
    }

    /// Keeps the sign-in, 0600.
    ///
    /// # Errors
    /// The I/O error; `InvalidInput` for an origin that is not a hosted
    /// Clax's.
    pub fn save(&self, home: &Home) -> std::io::Result<()> {
        let dir = dir(home, &self.origin).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a hosted Clax")
        })?;
        private_dir(&home.hosted_dir())?;
        write_json(
            &dir.join(PENDING),
            &StoredPending {
                version: FILE_VERSION,
                origin: self.origin.clone(),
                device_code: self.device_code.expose().to_string(),
                verification_url: self.verification_url.clone(),
                expires_at: self.expires_at.clone(),
                interval_s: self.interval_s,
                ask_home: self.ask_home,
            },
        )
    }

    /// Forgets the sign-in to `origin` that waited.
    pub fn remove(home: &Home, origin: &str) {
        if let Some(d) = dir(home, origin) {
            let _ = std::fs::remove_file(d.join(PENDING));
        }
    }

    /// Whether the code still works at `now`.
    pub fn live_at(&self, now: DateTime<Utc>) -> bool {
        DateTime::parse_from_rfc3339(&self.expires_at).is_ok_and(|t| now < t)
    }
}

/// What a poll of [`DEVICE_TOKEN_PATH`] answered.
#[derive(Debug)]
pub enum Polled {
    /// Approved: the sign-in, and whether the person agreed to keep new
    /// artifacts there (`home`; false from a hosted Clax that does not ask).
    Approved {
        sign_in: SignIn,
        home: bool,
    },
    /// Not decided yet (`authorization_pending`, `slow_down`).
    Waiting,
    Denied,
    /// The code expired, or was used.
    Expired,
    /// Anything else, as a sentence.
    Failed(String),
}

/// Reads the answer (`status`, `v`) of the hosted Clax at `origin` to a
/// poll of [`DEVICE_TOKEN_PATH`], made at `now`.
pub fn polled(origin: &str, status: u16, v: &Value, now: DateTime<Utc>) -> Polled {
    let code = v["error"]["code"].as_str().unwrap_or_default();
    match (status, code) {
        (200, _) => match v["token"].as_str().filter(|t| !t.is_empty()) {
            Some(token) => Polled::Approved {
                sign_in: SignIn {
                    origin: origin.to_string(),
                    token: Secret::new(token.to_string()),
                    grant_id: v["grant_id"].as_str().unwrap_or_default().to_string(),
                    person_id: v["person"]["public_id"].as_str().map(str::to_string),
                    person_name: v["person"]["display_name"].as_str().map(str::to_string),
                    signed_in_at: now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                },
                home: v["home"] == true,
            },
            None => Polled::Failed(format!("{origin} approved the sign-in with no token")),
        },
        (400, "authorization_pending" | "slow_down") => Polled::Waiting,
        (400, "access_denied") => Polled::Denied,
        (400, "expired_token") => Polled::Expired,
        _ => Polled::Failed(format!(
            "{origin} answered the sign-in {status}{}",
            if code.is_empty() {
                String::new()
            } else {
                format!(" {}", crate::feedback::one_line(code))
            }
        )),
    }
}

/// Whether the hosted Clax's refusal (`status`, `v`) says it does not know
/// request field `field`: one from before the field, asked again without
/// it.
pub fn unknown_field(status: u16, v: &Value, field: &str) -> bool {
    status == 400
        && v["error"]["code"] == "invalid_json"
        && v["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains(field))
}

#[derive(Serialize, Deserialize)]
struct Asked {
    version: u32,
    /// RFC 3339: until when no client starts another sign-in there.
    until: String,
}

/// Until when the clients start no sign-in to `origin`, when one they
/// started was denied or never answered less than [`HOLD_OFF_S`] before
/// `now`; `None` when they may.
pub fn held_off(home: &Home, origin: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let path = dir(home, origin)?.join(ASKED);
    let a: Asked = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let until = DateTime::parse_from_rfc3339(&a.until).ok()?.to_utc();
    (a.version == FILE_VERSION && now < until).then_some(until)
}

/// Notes that a client put a sign-in to `origin` in front of the person at
/// `now`: until it is approved ([`clear_hold_off`]), no other is started
/// for [`HOLD_OFF_S`].
///
/// # Errors
/// The I/O error.
pub fn hold_off(home: &Home, origin: &str, now: DateTime<Utc>) -> std::io::Result<()> {
    let dir = dir(home, origin).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a hosted Clax")
    })?;
    private_dir(&home.hosted_dir())?;
    let until = now + chrono::Duration::seconds(HOLD_OFF_S);
    write_json(
        &dir.join(ASKED),
        &Asked {
            version: FILE_VERSION,
            until: until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        },
    )
}

/// The person approved the sign-in to `origin`: nothing is held off.
pub fn clear_hold_off(home: &Home, origin: &str) {
    if let Some(d) = dir(home, origin) {
        let _ = std::fs::remove_file(d.join(ASKED));
    }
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

    fn at(t: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(t).unwrap().to_utc()
    }

    #[cfg(unix)]
    fn mode_of(p: &Path) -> u32 {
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
            assert_eq!(mode_of(&home.hosted_dir().join("clax.dev")), 0o700);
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
        assert!(sign_in("https://sam:pw@clax.dev").save(&home).is_err());
        // A file planted in another origin's directory names no sign-in.
        let planted = home.hosted_dir().join("evil.example");
        std::fs::create_dir_all(&planted).unwrap();
        sign_in("https://bank.example").save(&home).unwrap();
        std::fs::copy(
            home.hosted_dir().join("bank.example/signin.json"),
            planted.join("signin.json"),
        )
        .unwrap();
        std::fs::remove_dir_all(home.hosted_dir().join("bank.example")).unwrap();
        assert!(
            SignIn::all(&home)
                .iter()
                .all(|s| s.origin != "https://bank.example")
        );
    }

    #[test]
    fn no_two_origins_share_a_directory() {
        let names: Vec<Option<String>> = [
            "https://clax.dev",
            "http://localhost:8788",
            "https://localhost:8788",
            "https://localhost_8788",
            "http://127.0.0.1:8788",
            "http://[::1]:8788",
        ]
        .iter()
        .map(|o| dir_name(o))
        .collect();
        assert_eq!(
            names,
            [
                Some("clax.dev".to_string()),
                Some("localhost_8788".into()),
                Some("localhost_8788_https".into()),
                Some("localhost_x5f8788".into()),
                Some("127.0.0.1_8788".into()),
                Some("_x5b_x3a_x3a1_x5d_8788".into()),
            ]
        );
    }

    #[test]
    fn a_sign_in_is_its_exact_origins_alone() {
        let (_d, home) = home();
        sign_in("https://clax.dev").save(&home).unwrap();
        sign_in("http://localhost:8788").save(&home).unwrap();
        let on = |u: &str| SignIn::of_url(&home, u).map(|s| s.origin);
        let dev = Some("https://clax.dev".to_string());
        assert_eq!(on("https://clax.dev/a/7q3k9mzx2b4t"), dev);
        assert_eq!(on(" https://CLAX.dev:443/a/7q3k9mzx2b4t/v/2 "), dev);
        assert_eq!(
            on("http://localhost:8788/a/7q3k9mzx2b4t").as_deref(),
            Some("http://localhost:8788")
        );
        for other in [
            // Another scheme, port or host.
            "http://clax.dev/a/7q3k9mzx2b4t",
            "https://clax.dev:8443/a/7q3k9mzx2b4t",
            "https://localhost:8788/a/7q3k9mzx2b4t",
            "http://localhost:8789/a/7q3k9mzx2b4t",
            "http://127.0.0.1:8788/a/7q3k9mzx2b4t",
            // Names that resemble it.
            "https://7q3k9mzx2b4t.clax.dev/",
            "https://evilclax.dev/a/7q3k9mzx2b4t",
            "https://clax.dev.example/a/7q3k9mzx2b4t",
            "https://clax.dev@evil.example/a/7q3k9mzx2b4t",
            "https://clax.dev%2f@evil.example/a/7q3k9mzx2b4t",
            // Credentials in the URL.
            "https://sam@clax.dev/a/7q3k9mzx2b4t",
            "https://sam:pw@clax.dev/a/7q3k9mzx2b4t",
            "7q3k9mzx2b4t",
            "clax.dev/a/7q3k9mzx2b4t",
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

    #[test]
    fn a_refused_token_is_used_no_more_until_a_new_sign_in() {
        let (_d, home) = home();
        let s = sign_in("https://clax.dev");
        s.save(&home).unwrap();
        // A sign-in replaced since is not the one refused.
        let mut older = sign_in("https://clax.dev");
        older.token = Secret::new("cxa_older".into());
        refuse(&older.remote(&home));
        assert!(SignIn::load(&home, "https://clax.dev").is_some());

        refuse(&s.remote(&home));
        assert!(SignIn::load(&home, "https://clax.dev").is_none());
        assert!(SignIn::of_url(&home, "https://clax.dev/a/7q3k9mzx2b4t").is_none());
        assert!(SignIn::all(&home).is_empty());
        assert_eq!(
            SignIn::refused_token(&home, "https://clax.dev")
                .unwrap()
                .expose(),
            "cxa_token"
        );
        #[cfg(unix)]
        assert_eq!(
            mode_of(&home.hosted_dir().join("clax.dev/signin.json")),
            0o600
        );

        let mut again = sign_in("https://clax.dev");
        again.token = Secret::new("cxa_new".into());
        again.save(&home).unwrap();
        let now = SignIn::load(&home, "https://clax.dev").unwrap();
        assert_eq!(now.token.expose(), "cxa_new");
        assert!(SignIn::refused_token(&home, "https://clax.dev").is_none());
    }

    #[test]
    fn a_device_sign_in_asks_for_home_only_when_told_and_reads_its_answers() {
        assert_eq!(
            PendingSignIn::request("Clax on mbp", false),
            json!({"client_name": "Clax on mbp"})
        );
        assert_eq!(
            PendingSignIn::request("Clax on mbp", true),
            json!({"client_name": "Clax on mbp", "ask_home": true})
        );
        let answer = |page: &str| {
            json!({"device_code": "cxd_1", "user_code": "WXYZ-4821",
                   "verification_uri_complete": page,
                   "expires_at": "2026-12-01T10:10:00Z", "interval": 5})
        };
        let p = PendingSignIn::started(
            "https://clax.dev",
            &answer("https://clax.dev/device?code=WXYZ-4821"),
            true,
        )
        .unwrap();
        assert_eq!((p.interval_s, p.ask_home), (5, true));
        assert!(p.live_at(at("2026-12-01T10:09:59Z")));
        assert!(!p.live_at(at("2026-12-01T10:10:00Z")));
        let shown = format!("{p:?}");
        assert!(
            !shown.contains("cxd_") && !shown.contains("WXYZ"),
            "{shown}"
        );
        // An approval page on another origin is not opened.
        for page in [
            "https://evil.example/device?code=WXYZ-4821",
            "https://clax.dev@evil.example/device",
            "https://sam@clax.dev/device",
            "http://clax.dev/device",
            "",
        ] {
            assert!(
                PendingSignIn::started("https://clax.dev", &answer(page), false).is_err(),
                "{page}"
            );
        }

        let now = at("2026-12-01T10:01:00Z");
        let refusal = |code: &str| json!({"error": {"code": code, "message": "no"}});
        let p = |status, v: &Value| polled("https://clax.dev", status, v, now);
        assert!(matches!(
            p(400, &refusal("authorization_pending")),
            Polled::Waiting
        ));
        assert!(matches!(p(400, &refusal("slow_down")), Polled::Waiting));
        assert!(matches!(p(400, &refusal("access_denied")), Polled::Denied));
        assert!(matches!(p(400, &refusal("expired_token")), Polled::Expired));
        assert!(matches!(p(503, &refusal("busy")), Polled::Failed(_)));
        assert!(matches!(p(200, &json!({})), Polled::Failed(_)));
        let issued = json!({"token": "cxa_new", "grant_id": "g2",
            "person": {"public_id": "pub1", "display_name": "Sam"}});
        let Polled::Approved { sign_in, home } = p(200, &issued) else {
            panic!("approved");
        };
        assert_eq!(sign_in.token.expose(), "cxa_new");
        assert_eq!(sign_in.signed_in_at, "2026-12-01T10:01:00Z");
        assert!(!home, "a hosted Clax that does not ask says no");
        let mut with_home = issued.clone();
        with_home["home"] = json!(true);
        assert!(matches!(
            p(200, &with_home),
            Polled::Approved { home: true, .. }
        ));

        let unknown = json!({"error": {"code": "invalid_json",
            "message": "unknown field `ask_home`, expected one of `client_name`"}});
        assert!(unknown_field(400, &unknown, "ask_home"));
        assert!(!unknown_field(400, &unknown, "return_to"));
        assert!(!unknown_field(400, &refusal("invalid_args"), "ask_home"));
    }

    #[test]
    fn a_pending_sign_in_and_its_hold_off_are_kept_privately() {
        let (_d, home) = home();
        let origin = "https://clax.dev";
        assert!(PendingSignIn::load(&home, origin).is_none());
        let p = PendingSignIn {
            origin: origin.into(),
            device_code: Secret::new("cxd_1".into()),
            verification_url: "https://clax.dev/device?code=WXYZ-4821".into(),
            expires_at: "2026-12-01T10:10:00Z".into(),
            interval_s: 5,
            ask_home: true,
        };
        p.save(&home).unwrap();
        #[cfg(unix)]
        assert_eq!(
            mode_of(&home.hosted_dir().join("clax.dev/pending.json")),
            0o600
        );
        let kept = PendingSignIn::load(&home, origin).unwrap();
        assert_eq!(kept.device_code.expose(), "cxd_1");
        assert!(kept.ask_home);

        let asked = at("2026-12-01T10:00:00Z");
        assert!(held_off(&home, origin, asked).is_none());
        hold_off(&home, origin, asked).unwrap();
        assert_eq!(
            held_off(&home, origin, at("2026-12-02T09:59:59Z")),
            Some(at("2026-12-02T10:00:00Z"))
        );
        assert!(held_off(&home, origin, at("2026-12-02T10:00:00Z")).is_none());
        assert!(held_off(&home, "https://other.example", asked).is_none());
        // Removing the sign-in keeps what holds a new ask off.
        sign_in(origin).save(&home).unwrap();
        SignIn::remove(&home, origin);
        assert!(held_off(&home, origin, asked).is_some());
        clear_hold_off(&home, origin);
        assert!(held_off(&home, origin, asked).is_none());
        PendingSignIn::remove(&home, origin);
        assert!(PendingSignIn::load(&home, origin).is_none());
    }
}
