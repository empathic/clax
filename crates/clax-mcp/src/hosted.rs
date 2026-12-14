//! The hosted Clax instances one agent session's tools reach directly.
//!
//! A tool call that names an artifact on a hosted Clax the person is
//! signed in to ([`clax_core::hosted::SignIn`]) is made by the tools
//! themselves to that Clax, in a session they register there for the agent
//! session, as the local one is registered. Nothing of it passes through
//! the local daemon. [`Hosted`] keeps the tools of each hosted Clax the
//! session has reached, and which artifacts it has seen there, so an ID
//! alone names its Clax for the rest of the session.
//!
//! The tools also sign this machine in themselves, by device code
//! ([`post`]), to a hosted Clax ([`Hosted::is_hosted_clax`]) the first
//! time a call needs it.

use crate::render::Handover;
use crate::tools::ClaxTools;
use clax_core::Home;
use clax_core::hosted::SignIn;
use clax_core::secret::Secret;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The hosted Clax instances of `home` as one agent session reaches them.
#[derive(Clone)]
pub struct Hosted {
    home: Home,
    machine: String,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// The tools of each hosted Clax reached, by origin, with the token
    /// they send.
    tools: BTreeMap<String, (Secret, ClaxTools)>,
    /// The origin each artifact seen on a hosted Clax is on, and each
    /// question or approval asked there, by its ID.
    artifacts: BTreeMap<String, String>,
    /// The origin each artifact a hosted Clax's feedback named is on, by
    /// its ID: weaker than [`State::artifacts`], it never takes an ID the
    /// local Clax holds.
    heard: BTreeMap<String, String>,
    /// The tools of the session's own Clax, once a call was made elsewhere.
    local: Option<ClaxTools>,
    /// Feedback a Clax handed over that no tool result has carried yet.
    held: Option<Handover>,
    /// Every token the session's tools sent a hosted Clax, which no result
    /// repeats ([`Hosted::redact`]).
    tokens: Vec<Secret>,
    /// Whether each origin that answered said it is a hosted Clax.
    claxes: BTreeMap<String, bool>,
}

impl Hosted {
    /// No hosted Clax reached yet.
    pub fn new(home: Home) -> Hosted {
        Hosted {
            home,
            machine: clax_core::hosted::machine_name(),
            state: Arc::default(),
        }
    }

    /// Whether `origin` says it is a hosted Clax (`GET /.well-known/clax`):
    /// one the tools sign this machine in to. Its answer is kept for the
    /// session; an origin that could not be reached, or was too busy to
    /// say (429, 5xx), is asked again.
    pub async fn is_hosted_clax(&self, origin: &str) -> bool {
        if let Some(known) = self.state().claxes.get(origin) {
            return *known;
        }
        let Ok((status, v)) = get(origin, "/.well-known/clax").await else {
            return false;
        };
        if status == 429 || status >= 500 {
            return false;
        }
        let hosted = status == 200
            && serde_json::from_value::<clax_core::discovery::Discovery>(v)
                .is_ok_and(|d| d.is_clax() && d.kind == "hosted");
        self.state().claxes.insert(origin.to_string(), hosted);
        hosted
    }

    /// The same home, for another agent session: nothing reached yet.
    pub fn fresh(&self) -> Hosted {
        Hosted {
            state: Arc::default(),
            ..self.clone()
        }
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    pub fn machine(&self) -> &str {
        &self.machine
    }

    /// The state, with the tools of every hosted Clax whose sign-in is gone
    /// (removed, refused there, or replaced with another token) dropped:
    /// they send its token no more. The IDs seen there still name it, to
    /// say to sign in again.
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let gone: Vec<String> = st
            .tools
            .iter()
            .filter(|(origin, (token, _))| {
                SignIn::load(&self.home, origin).is_none_or(|s| s.token.expose() != token.expose())
            })
            .map(|(origin, _)| origin.clone())
            .collect();
        for origin in gone {
            st.tools.remove(&origin);
        }
        st
    }

    /// The tools of the hosted Clax `sign_in` is to, made by `make` on
    /// first use, and again once the sign-in's token is another.
    pub fn tools(&self, sign_in: &SignIn, make: impl FnOnce() -> ClaxTools) -> ClaxTools {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let held = st
            .tools
            .get(&sign_in.origin)
            .is_some_and(|(token, _)| token.expose() == sign_in.token.expose());
        if !held {
            st.tokens.push(sign_in.token.clone());
            let made = (sign_in.token.clone(), make());
            st.tools.insert(sign_in.origin.clone(), made);
        }
        st.tools[&sign_in.origin].1.clone()
    }

    /// The tools of every hosted Clax reached, by origin.
    pub fn reached(&self) -> Vec<ClaxTools> {
        self.state()
            .tools
            .values()
            .map(|(_, t)| t.clone())
            .collect()
    }

    /// Keeps `local`, the tools of the session's own Clax, for the tools
    /// of a hosted one to find ([`Hosted::others`]).
    pub fn set_local(&self, local: &ClaxTools) {
        self.state().local.get_or_insert_with(|| local.clone());
    }

    /// The tools of every Clax the session reached but the hosted one at
    /// `origin`: its own Clax's, then the other hosted ones'.
    pub fn others(&self, origin: &str) -> Vec<ClaxTools> {
        let st = self.state();
        let hosted = st.tools.iter().filter(|(o, _)| o.as_str() != origin);
        st.local
            .iter()
            .chain(hosted.map(|(_, (_, t))| t))
            .cloned()
            .collect()
    }

    /// Keeps handover `h` for the next tool result.
    pub fn hold(&self, h: Handover) {
        let mut st = self.state();
        st.held = Some(match st.held.take() {
            Some(held) => held.and(h),
            None => h,
        });
    }

    /// What was held, which is held no longer.
    pub fn take_held(&self) -> Handover {
        self.state().held.take().unwrap_or_default()
    }

    /// Notes that artifact `id`, or the question or approval `id`, is on
    /// the hosted Clax at `origin`. Text that is no ID of theirs is not
    /// noted, and an ID noted already keeps its Clax.
    pub fn saw(&self, id: &str, origin: &str) {
        if clax_core::ArtifactId::parse(id).is_ok() || clax_core::is_ulid(id) {
            self.state()
                .artifacts
                .entry(id.to_string())
                .or_insert_with(|| origin.to_string());
        }
    }

    /// Notes that feedback from the hosted Clax at `origin` named artifact
    /// `id` ([`Hosted::heard_of`]).
    pub fn heard(&self, id: &str, origin: &str) {
        if clax_core::ArtifactId::parse(id).is_ok() {
            self.state()
                .heard
                .entry(id.to_string())
                .or_insert_with(|| origin.to_string());
        }
    }

    /// The hosted Clax artifact, question or approval `id` was seen on.
    pub fn origin_of(&self, id: &str) -> Option<String> {
        self.state().artifacts.get(id).cloned()
    }

    /// The hosted Clax whose feedback named artifact `id`, which the
    /// caller routes there only when the local Clax does not hold it.
    pub fn heard_of(&self, id: &str) -> Option<String> {
        self.state().heard.get(id).cloned()
    }

    /// `result` with every token the session's tools sent a hosted Clax
    /// replaced by `[redacted]`: whatever a hosted Clax answers, a result
    /// repeats no token.
    pub fn redact(&self, mut result: CallToolResult) -> CallToolResult {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for block in &mut result.content {
            let Some(text) = block.as_text().map(|t| t.text.clone()) else {
                continue;
            };
            let clean = st
                .tokens
                .iter()
                .filter(|t| !t.expose().is_empty())
                .fold(text.clone(), |s, t| s.replace(t.expose(), "[redacted]"));
            if clean != text {
                *block = ContentBlock::text(clean);
            }
        }
        result
    }
}

/// `POST`s JSON `body` to `path` on the hosted Clax at `origin`, with no
/// credential, following no redirect: its status and its answer, read up
/// to [`clax_core::hosted::MAX_DEVICE_ANSWER_BYTES`] (an answer that is
/// not JSON reads as null).
///
/// # Errors
/// A sentence, when the hosted Clax cannot be reached or answers too much.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn post(origin: &str, path: &str, body: &Value) -> Result<(u16, Value), String> {
    let c = crate::client::http_client();
    answer(origin, c.post(format!("{origin}{path}")).json(body)).await
}

/// `GET`s `path` on `origin`, as [`post`] sends.
#[cfg(not(target_arch = "wasm32"))]
async fn get(origin: &str, path: &str) -> Result<(u16, Value), String> {
    answer(
        origin,
        crate::client::http_client().get(format!("{origin}{path}")),
    )
    .await
}

#[cfg(not(target_arch = "wasm32"))]
async fn answer(origin: &str, req: reqwest::RequestBuilder) -> Result<(u16, Value), String> {
    let unreachable = |e: reqwest::Error| format!("{origin} could not be reached: {e}");
    let mut res = req.send().await.map_err(unreachable)?;
    let status = res.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(unreachable)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > clax_core::hosted::MAX_DEVICE_ANSWER_BYTES {
            return Err(format!("{origin} answered more than a sign-in holds"));
        }
    }
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

/// A Worker's tools sign no machine in.
#[cfg(target_arch = "wasm32")]
pub(crate) async fn post(origin: &str, _path: &str, _body: &Value) -> Result<(u16, Value), String> {
    Err(format!(
        "{origin} is signed in to from a native client only"
    ))
}

#[cfg(target_arch = "wasm32")]
async fn get(origin: &str, _path: &str) -> Result<(u16, Value), String> {
    Err(format!("{origin} is asked from a native client only"))
}

/// Has agent token `token` revoke itself on the hosted Clax at `origin`.
/// A failure is logged: the token stays until revoked on its People page.
pub(crate) async fn revoke(origin: &str, token: &Secret) {
    let sent = crate::client::http_client()
        .delete(format!("{origin}{}", clax_core::hosted::SELF_REVOKE_PATH))
        .bearer_auth(token.expose())
        .send()
        .await;
    if !sent.is_ok_and(|r| r.status().is_success()) {
        tracing::warn!(origin, "a sign-in's spare token was not revoked there");
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn an_id_keeps_the_clax_it_was_seen_on_and_feedback_claims_none() {
        let dir = tempfile::tempdir().unwrap();
        let hosted = Hosted::new(Home::at(dir.path().join("home")));
        let (a, b) = ("https://a.example", "https://b.example");
        hosted.saw("7q3k9mzx2b4t", a);
        hosted.saw("7q3k9mzx2b4t", b);
        assert_eq!(hosted.origin_of("7q3k9mzx2b4t").as_deref(), Some(a));
        // Named in feedback alone: heard, not seen.
        hosted.heard("8r4m2nqy3c5v", b);
        assert_eq!(hosted.origin_of("8r4m2nqy3c5v"), None);
        assert_eq!(hosted.heard_of("8r4m2nqy3c5v").as_deref(), Some(b));
        hosted.heard("8r4m2nqy3c5v", a);
        assert_eq!(hosted.heard_of("8r4m2nqy3c5v").as_deref(), Some(b));
        hosted.heard("not an id", b);
        assert_eq!(hosted.heard_of("not an id"), None);
    }

    #[test]
    fn a_sign_in_replaced_with_another_token_gets_new_tools() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at(dir.path().join("home"));
        let hosted = Hosted::new(home.clone());
        let sign_in = |token: &str| SignIn {
            origin: "https://clax.example".into(),
            token: Secret::new(token.into()),
            grant_id: "g1".into(),
            person_id: None,
            person_name: None,
            signed_in_at: String::new(),
        };
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            ClaxTools::new(
                crate::client::DaemonClient::new("http://127.0.0.1:9".into(), String::new(), None),
                "http://localhost:9".into(),
                None,
                std::path::PathBuf::new(),
            )
        };
        let old = sign_in("cxa_old");
        old.save(&home).unwrap();
        hosted.tools(&old, make);
        hosted.tools(&old, make);
        assert_eq!(made.get(), 1);
        assert_eq!(hosted.reached().len(), 1);

        let new = sign_in("cxa_new");
        new.save(&home).unwrap();
        assert!(hosted.reached().is_empty());
        hosted.tools(&new, make);
        assert_eq!(made.get(), 2);
        assert_eq!(hosted.reached().len(), 1);
        let shown = hosted.redact(CallToolResult::success(vec![ContentBlock::text(
            "cxa_old cxa_new",
        )]));
        assert_eq!(
            shown.content[0].as_text().unwrap().text,
            "[redacted] [redacted]"
        );
    }
}
