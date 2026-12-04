//! A local daemon's remotes and its home's hosted sign-ins
//! ([`clax_core::hosted`]) kept the same, so a person signs in to a hosted
//! Clax once: the daemon pushes with the token, and the MCP shim, the
//! hooks and the CLI reach that Clax with it directly.
//!
//! - A remote that connects has its token written as the home's sign-in
//!   ([`keep`]); one removed, or whose token the remote refused, has it
//!   forgotten ([`forget`]).
//! - A sign-in a client made itself, which the store holds no connected
//!   remote for, is taken in as one ([`sync`], run when the daemon starts
//!   and before it answers what a URL names or lists its remotes). A
//!   remote whose token a client found refused there
//!   ([`clax_core::hosted::refuse`]) is signed out.
//!
//! The Clax app's sign-in ([`clax_store::remotes::CLIENT_KIND_APP`]) is its
//! person's device, with rights an agent's token has not: it is never
//! written as a sign-in. Only a remote known to hold an agent token
//! ([`CLIENT_KIND_AGENT`]) is: one signed in before kinds were kept is
//! written once the sync learns its kind, and a sign-in holding a token
//! learned to be the app's is removed ([`learned_kind`]). A hosted daemon
//! has no remotes, and none of this.

use crate::public;
use clax_core::hosted::SignIn;
use clax_http::state::AppState;
use clax_store::remotes::{CLIENT_KIND_AGENT, CLIENT_KIND_APP, Remote, SignedInAs};

/// Whether `r`'s token is one the home's clients may use.
fn shared(r: &Remote) -> bool {
    r.status == "connected" && r.client_kind.as_deref() == Some(CLIENT_KIND_AGENT)
}

/// Writes connected remote `r`'s token as the home's sign-in to its
/// origin. A failure is logged: the daemon's own use of the remote goes on.
pub async fn keep(s: &AppState, r: &Remote) {
    if s.hosted.is_some() || !shared(r) {
        return;
    }
    let id = r.id.clone();
    let token = match s.store_call(move |st| st.remote_token(&id)).await {
        Ok(Some(t)) => t,
        Ok(None) => return,
        Err(e) => {
            tracing::warn!(error = %e.message, "reading a remote's token failed");
            return;
        }
    };
    let sign_in = SignIn {
        origin: r.origin.clone(),
        token,
        grant_id: r.grant_id.clone().unwrap_or_default(),
        person_id: r.person_public_id.clone(),
        person_name: r.person_name.clone(),
        signed_in_at: r.connected_at.clone().unwrap_or_default(),
    };
    if let Err(e) = sign_in.save(&s.home) {
        tracing::warn!(
            origin = r.origin.as_str(),
            "keeping the sign-in failed: {e}"
        );
    }
}

/// Forgets the home's sign-in to `origin`.
pub fn forget(s: &AppState, origin: &str) {
    if s.hosted.is_none() {
        SignIn::remove(&s.home, origin);
    }
}

/// Makes the remotes and the home's sign-ins agree: each connected
/// remote's sign-in is written when the home has none to its origin, and
/// each sign-in with no connected remote is taken in as one.
pub async fn sync(s: &AppState) {
    if s.hosted.is_some() {
        return;
    }
    let home = s.home.clone();
    let Ok(signed_in) = clax_rt::spawn_blocking(move || SignIn::all(&home)).await else {
        return;
    };
    let remotes = match s.store_call(|st| st.remotes()).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(error = %e.message, "listing the remotes failed");
            return;
        }
    };
    for r in remotes.iter().filter(|r| shared(r)) {
        if signed_in.iter().any(|i| i.origin == r.origin) {
            continue;
        }
        // A client found this remote's token refused there: the remote is
        // signed out, as when the daemon finds it so itself.
        if let Some(refused) = SignIn::refused_token(&s.home, &r.origin) {
            let id = r.id.clone();
            let held = s.store_call(move |st| st.remote_token(&id)).await;
            if held.is_ok_and(|t| t.is_some_and(|t| t.expose() == refused.expose())) {
                public::sign_out(s, r).await;
                continue;
            }
        }
        keep(s, r).await;
    }
    let mut adopted = false;
    for i in signed_in {
        if remotes
            .iter()
            .any(|r| r.origin == i.origin && r.status == "connected")
        {
            continue;
        }
        let signed = SignedInAs {
            token: i.token.clone(),
            person_public_id: i.person_id.clone().unwrap_or_default(),
            person_name: i.person_name.clone(),
            grant_id: i.grant_id.clone(),
        };
        let (origin, name) = (i.origin.clone(), public::default_name(&i.origin));
        match s
            .store_call(move |st| st.adopt_remote(&origin, &name, &signed))
            .await
        {
            Ok(Some(_)) => adopted = true,
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(origin = i.origin.as_str(), error = %e.message, "taking in a sign-in failed")
            }
        }
    }
    if adopted {
        crate::routes::remotes::owner_only(&s.home);
        s.linked.links_changed();
    }
}

/// The sync learned the kind of remote `r` (signed in before kinds were
/// kept), which holds `token`: an agent token is written as the home's
/// sign-in; the Clax app's is removed from it, if a build that shared it
/// wrote it there.
pub async fn learned_kind(s: &AppState, r: &Remote, token: &clax_core::Secret) {
    if s.hosted.is_some() {
        return;
    }
    if r.client_kind.as_deref() == Some(CLIENT_KIND_APP) {
        if SignIn::load(&s.home, &r.origin).is_some_and(|i| i.token.expose() == token.expose()) {
            SignIn::remove(&s.home, &r.origin);
        }
    } else {
        keep(s, r).await;
    }
}
