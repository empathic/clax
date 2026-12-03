//! Where a run's page calls go on the daemon
//! (`clax_bot::page_calls::PageRoute`): to a registration of the pages'
//! hub ([`clax_http::state::AppState::bot_pages`]) of the run's clax and
//! person, only while the clax declares `bot` with its approval in force,
//! and only for a person who answers for the clax ([`answers_for`]).

use clax_bot::bot_surfaces::OwnerKey;
use clax_bot::page_calls::PageRoute;
use clax_bot_sandbox::HostError;
use clax_core::ArtifactId;
use clax_http::state::AppState;
use clax_store::bot_runs::Run;

/// Whether `person` (`*owner`, or a person's public ID) answers for the
/// clax `aid`, as its page's `bot` capability is served to them: on a
/// person's own Clax (not `hosted`) the owner alone; on a hosted one the
/// page's maker (`Store::artifact_created_by`, as
/// `clax_http::agent::administers` reads it), who stands there where the
/// owner stands on their own Clax, so the instance's admin answers only for
/// a page they made.
///
/// # Errors
/// The store's.
pub fn answers_for(
    st: &clax_store::Store,
    hosted: bool,
    person: &str,
    aid: &str,
) -> clax_core::Result<bool> {
    let owner = person == clax_store::roles::OWNER;
    if !hosted {
        return Ok(owner);
    }
    st.artifact_created_by(aid, (!owner).then_some(person))
}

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

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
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
        // A page is served to who answers for the clax alone
        // (`routes::bot_pages`).
        let (aid, person, hosted) = (
            row.artifact_id.clone(),
            row.person.clone(),
            self.state.hosted.is_some(),
        );
        let (answers, in_force) = self
            .state
            .store
            .call(move |st| {
                let answers = answers_for(st, hosted, &person, &aid)?;
                Ok((
                    answers,
                    st.capabilities_in_force(&ArtifactId::parse(&aid)?)?,
                ))
            })
            .await
            .map_err(|e| {
                HostError::new(
                    "unavailable",
                    format!("the clax's capabilities could not be read: {e}"),
                )
                .retryable()
            })?;
        if !answers {
            return Err(HostError::new(
                "unavailable",
                "no page of this clax answers this run's person: its page operations are \
                 served only to who answers for the clax (its owner, or on a hosted Clax its \
                 maker). Nothing happened",
            ));
        }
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
