//! The hosted Clax instances one agent session's tools reach directly.
//!
//! A tool call that names an artifact on a hosted Clax the person is
//! signed in to ([`clax_core::hosted::SignIn`]) is made by the tools
//! themselves to that Clax, in a session they register there for the agent
//! session, as the local one is registered. Nothing of it passes through
//! the local daemon. [`Hosted`] keeps the tools of each hosted Clax the
//! session has reached, and which artifacts it has seen there, so an ID
//! alone names its Clax for the rest of the session.

use crate::render::Handover;
use crate::tools::ClaxTools;
use clax_core::Home;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The hosted Clax instances of `home` as one agent session reaches them.
#[derive(Clone)]
pub struct Hosted {
    home: Home,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    /// The tools of each hosted Clax reached, by origin.
    tools: BTreeMap<String, ClaxTools>,
    /// The origin each artifact seen on a hosted Clax is on, by its ID.
    artifacts: BTreeMap<String, String>,
    /// The tools of the session's own Clax, once a call was made elsewhere.
    local: Option<ClaxTools>,
    /// Feedback a Clax handed over that no tool result has carried yet.
    held: Option<Handover>,
}

impl Hosted {
    /// No hosted Clax reached yet.
    pub fn new(home: Home) -> Hosted {
        Hosted {
            home,
            state: Arc::default(),
        }
    }

    /// The same home, for another agent session: nothing reached yet.
    pub fn fresh(&self) -> Hosted {
        Hosted::new(self.home.clone())
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The tools of the hosted Clax at `origin`, made by `make` on first
    /// use.
    pub fn tools(&self, origin: &str, make: impl FnOnce() -> ClaxTools) -> ClaxTools {
        self.state()
            .tools
            .entry(origin.to_string())
            .or_insert_with(make)
            .clone()
    }

    /// The tools of every hosted Clax reached, by origin.
    pub fn reached(&self) -> Vec<ClaxTools> {
        self.state().tools.values().cloned().collect()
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
            .chain(hosted.map(|(_, t)| t))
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

    /// Forgets the hosted Clax at `origin`: its sign-in ended.
    pub fn forget(&self, origin: &str) {
        let mut st = self.state();
        st.tools.remove(origin);
        st.artifacts.retain(|_, o| o != origin);
    }

    /// Notes that artifact `id` is on the hosted Clax at `origin`.
    pub fn saw(&self, id: &str, origin: &str) {
        self.state()
            .artifacts
            .insert(id.to_string(), origin.to_string());
    }

    /// The hosted Clax artifact `id` was seen on.
    pub fn origin_of(&self, id: &str) -> Option<String> {
        self.state().artifacts.get(id).cloned()
    }
}
