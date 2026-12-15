//! The connection `github`: sign-in with a GitHub account through a GitHub
//! OAuth App's web flow, with PKCE. Off unless the daemon has a client ID
//! and secret.
//!
//! - [`Connection::start`] makes a fresh `state` and PKCE verifier, kept
//!   in the flow cookie as its state (`<state>.<verifier>`), and sends the
//!   browser to GitHub's authorize page (scope `read:user`).
//! - [`Connection::finish`] checks the callback's `state` against the
//!   flow's, exchanges the code (with the verifier) server-side, and reads
//!   the account (`GET /user`) with the browser's own token: its numeric
//!   user ID is the identity's subject ([`GitHubUser::verified`]). The
//!   token is dropped there.
//!
//! The OAuth App's callback URL is the public origin and
//! [`CALLBACK_PATH`].

use super::{Connection, ConnectionError, FinishRequest, StartRequest, Started};
use base64::Engine as _;
use clax_store::identities::{GITHUB, GitHubUser, Protocol, VerifiedIdentity};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// GitHub's OAuth endpoints' base.
pub const GITHUB_OAUTH_BASE: &str = "https://github.com";
/// GitHub's REST API's base.
pub const GITHUB_API_BASE: &str = "https://api.github.com";
/// The callback's path: the OAuth App's callback URL is the public origin
/// and this.
pub const CALLBACK_PATH: &str = "/auth/github/callback";

/// A GitHub OAuth App the daemon signs people in with.
#[derive(Clone)]
pub struct GitHub {
    pub client_id: String,
    /// The OAuth App's secret, sent only to GitHub (never in [`Debug`]).
    pub client_secret: String,
    /// Where GitHub's OAuth pages are: [`GITHUB_OAUTH_BASE`], or a fake's.
    pub oauth_base: String,
    /// Where GitHub's API is: [`GITHUB_API_BASE`], or a fake's.
    pub api_base: String,
}

impl std::fmt::Debug for GitHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHub")
            .field("client_id", &self.client_id)
            .field("oauth_base", &self.oauth_base)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

impl GitHub {
    /// The OAuth App `client_id` with `client_secret`; `None` when either
    /// is empty. GitHub's bases are `oauth_base` and `api_base`, or
    /// GitHub's own when `None` or empty.
    pub fn new(
        client_id: &str,
        client_secret: &str,
        oauth_base: Option<&str>,
        api_base: Option<&str>,
    ) -> Option<GitHub> {
        let (id, secret) = (client_id.trim(), client_secret.trim());
        if id.is_empty() || secret.is_empty() {
            return None;
        }
        let base = |b: Option<&str>, d: &str| {
            b.map(str::trim)
                .filter(|b| !b.is_empty())
                .unwrap_or(d)
                .trim_end_matches('/')
                .to_string()
        };
        Some(GitHub {
            client_id: id.to_string(),
            client_secret: secret.to_string(),
            oauth_base: base(oauth_base, GITHUB_OAUTH_BASE),
            api_base: base(api_base, GITHUB_API_BASE),
        })
    }

    /// Exchanges `code` (with `verifier`) for a token and reads its
    /// account.
    async fn fetch_user(
        &self,
        code: &str,
        verifier: &str,
        redirect_uri: &str,
    ) -> Result<GitHubUser, String> {
        let http = reqwest::Client::new();
        let form = [
            ("client_id", self.client_id.as_str()),
            ("client_secret", self.client_secret.as_str()),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("code_verifier", verifier),
        ];
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form)
            .finish();
        let res = timeout(
            http.post(format!("{}/login/oauth/access_token", self.oauth_base))
                .header("accept", "application/json")
                .header("content-type", "application/x-www-form-urlencoded")
                .header("user-agent", "clax")
                .body(body),
        )
        .send()
        .await
        .map_err(|e| format!("token exchange: {e}"))?;
        let t: TokenAnswer = res
            .json()
            .await
            .map_err(|e| format!("token exchange answer: {e}"))?;
        let Some(token) = t.access_token else {
            return Err(format!(
                "token exchange refused: {}",
                t.error.unwrap_or_default()
            ));
        };
        let res = timeout(
            http.get(format!("{}/user", self.api_base))
                .header("accept", "application/vnd.github+json")
                .header("authorization", format!("Bearer {token}"))
                .header("user-agent", "clax"),
        )
        .send()
        .await
        .map_err(|e| format!("GET /user: {e}"))?;
        if !res.status().is_success() {
            return Err(format!("GET /user answered {}", res.status()));
        }
        let u: UserAnswer = res
            .json()
            .await
            .map_err(|e| format!("GET /user answer: {e}"))?;
        Ok(GitHubUser {
            id: u.id,
            login: u.login,
            name: u.name,
            avatar_url: u.avatar_url,
        })
    }
}

/// The PKCE S256 challenge of `verifier`.
fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

#[derive(Deserialize)]
struct TokenAnswer {
    access_token: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct UserAnswer {
    id: i64,
    login: String,
    name: Option<String>,
    avatar_url: Option<String>,
}

fn timeout(r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        r.timeout(std::time::Duration::from_secs(20))
    }
    #[cfg(target_arch = "wasm32")]
    {
        r
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl Connection for GitHub {
    fn id(&self) -> &str {
        GITHUB
    }

    fn protocol(&self) -> Protocol {
        Protocol::GitHub
    }

    fn label(&self) -> &str {
        "GitHub"
    }

    fn callback_path(&self) -> String {
        CALLBACK_PATH.to_string()
    }

    async fn start(&self, req: StartRequest<'_>) -> Result<Started, ConnectionError> {
        let state = clax_core::secret::browser_code();
        let verifier = clax_core::secret::browser_code();
        let mut url = url::Url::parse(&format!("{}/login/oauth/authorize", self.oauth_base))
            .map_err(|e| ConnectionError::Upstream(format!("the OAuth base: {e}")))?;
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", req.redirect_uri)
            .append_pair("scope", "read:user")
            .append_pair("state", state.expose())
            .append_pair("code_challenge", &challenge(verifier.expose()))
            .append_pair("code_challenge_method", "S256")
            .append_pair("allow_signup", "true");
        Ok(Started {
            redirect: url.to_string(),
            flow: format!("{}.{}", state.expose(), verifier.expose()),
        })
    }

    async fn finish(&self, req: FinishRequest<'_>) -> Result<VerifiedIdentity, ConnectionError> {
        let (want, verifier) = req.flow.split_once('.').ok_or(ConnectionError::Flow)?;
        let state = req.query.get("state").map(String::as_str).unwrap_or("");
        if req.query.contains_key("error") {
            return Err(ConnectionError::Denied);
        }
        if state.is_empty()
            || !clax_core::secret::constant_time_eq(state.as_bytes(), want.as_bytes())
        {
            return Err(ConnectionError::Flow);
        }
        let code = req
            .query
            .get("code")
            .filter(|c| !c.is_empty())
            .ok_or(ConnectionError::NoCode)?;
        self.fetch_user(code, verifier, req.redirect_uri)
            .await
            .map(|u| u.verified())
            .map_err(ConnectionError::Upstream)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_rfc_7636s() {
        // RFC 7636 appendix B.
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn github_needs_a_client_id_and_secret_and_keeps_its_bases() {
        assert!(GitHub::new("id", "", None, None).is_none());
        assert!(GitHub::new(" ", "secret", None, None).is_none());
        let g = GitHub::new("id", "secret", None, Some("http://127.0.0.1:9/")).unwrap();
        assert_eq!(
            (g.oauth_base.as_str(), g.api_base.as_str()),
            (GITHUB_OAUTH_BASE, "http://127.0.0.1:9")
        );
        assert_eq!(
            (g.id(), g.label(), g.needs_handle(), g.callback_path()),
            ("github", "GitHub", false, CALLBACK_PATH.to_string())
        );
        assert!(!format!("{g:?}").contains("secret"));
    }
}
