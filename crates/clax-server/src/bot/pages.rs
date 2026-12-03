//! Where a run's page calls go on the daemon
//! (`clax_bot::page_calls::PageRoute`): to a registration of the pages'
//! hub ([`clax_http::state::AppState::bot_pages`]) of the run's clax and
//! person, and only while the clax declares `bot` with its approval in
//! force.

use clax_bot::bot_surfaces::OwnerKey;
use clax_bot::page_calls::PageRoute;
use clax_bot_sandbox::HostError;
use clax_core::ArtifactId;
use clax_http::state::AppState;
use clax_store::bot_runs::Run;

/// The daemon's [`PageRoute`], over its state.
pub struct ServerPages {
    state: AppState,
}

impl ServerPages {
    #[must_use]
    pub fn new(state: AppState) -> ServerPages {
        ServerPages { state }
    }
}

#[async_trait::async_trait]
impl PageRoute for ServerPages {
    fn pick(
        &self,
        owner: &OwnerKey,
        pack: &str,
        pack_hash: &str,
        definition: &str,
        op: &str,
    ) -> Option<String> {
        let pages = &self.state.bot_pages;
        pages
            .owned(owner, pack)
            .into_iter()
            .filter(|o| o.connected && o.hash == definition)
            .find(|o| {
                pages.page_tag(&o.id).is_some_and(|t| {
                    t.pack == pack
                        && t.pack_hash == pack_hash
                        && t.operations.iter().any(|x| x == op)
                })
            })
            .map(|o| o.id)
    }

    async fn allowed(&self, row: &Run) -> Result<(), HostError> {
        // A page is served to the clax's owner alone (`routes::bot_pages`).
        if row.person != clax_store::roles::OWNER {
            return Err(HostError::new(
                "unavailable",
                "no page of this clax answers this run's person: its page operations are \
                 served to the clax's owner alone. Nothing happened",
            ));
        }
        let aid = row.artifact_id.clone();
        let in_force = self
            .state
            .store
            .call(move |st| st.capabilities_in_force(&ArtifactId::parse(&aid)?))
            .await
            .map_err(|e| {
                HostError::new(
                    "unavailable",
                    format!("the clax's capabilities could not be read: {e}"),
                )
                .retryable()
            })?;
        if in_force.get("bot").is_none() {
            return Err(HostError::new(
                "unavailable",
                "this clax does not declare `bot` with its approval in force, so no page of it \
                 answers a run's calls. Nothing happened",
            ));
        }
        Ok(())
    }
}
