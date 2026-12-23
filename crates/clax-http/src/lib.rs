//! What every route of the daemon shares: its state (`AppState`) and the
//! store calls off the async runtime (`blocking`), the error answer
//! (`ApiError`), the browser confirmation of the decisions that matter
//! (`confirm`), who a request speaks for (`auth`, `identity`, `agent`,
//! `grant_auth`, `db_caller`, `viewer`, `extension`), the middleware
//! (`host`, `http_cache`, `live_access`, the audit context and journal),
//! the body limits and shared headers, the listener's socket options
//! (`conn`), the addresses that name this machine (`loopback`), the
//! suggestion of where a session asks its person (`surface`), the page
//! views a hosted Clax counts (`analytics`), and the JSON views of threads, questions, inbox items,
//! approvals, grants and artifacts (`views`). The routes themselves, the
//! router and `serve` are `clax-server`'s.

pub mod agent;
pub mod analytics;
pub mod app_data_host;
pub mod audit;
pub mod auth;
pub mod blocking;
pub mod bot;
pub mod bot_joins;
#[cfg(not(target_arch = "wasm32"))]
pub mod bot_surfaces;
pub mod canonical;
pub mod confirm;
#[cfg(not(target_arch = "wasm32"))]
pub mod conn;
pub mod content_policy;
pub mod db_caller;
pub mod discovery_cache;
pub mod error;
pub mod exports;
pub mod extension;
pub mod frame_load;
pub mod git_remotes;
pub mod github;
pub mod grant_auth;
pub mod headers;
pub mod host;
pub mod hosted;
pub mod http_cache;
pub mod identity;
pub mod jobs_owner;
pub mod limits;
pub mod live_access;
pub mod local_trust;
pub mod loopback;
#[cfg(not(target_arch = "wasm32"))]
pub mod net;
#[cfg(not(target_arch = "wasm32"))]
pub mod net_cache;
#[cfg(not(target_arch = "wasm32"))]
pub mod otel;
pub mod peer_user;
pub mod perf;
pub mod pushes;
pub mod remote_drivers;
pub mod reporter;
pub mod request_id;
pub mod seats;
pub mod settings;
pub mod site_access;
pub mod socket_caps;
pub mod state;
pub mod stripe_webhook;
pub mod surface;
pub mod tailnet;
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod test_util;
pub mod viewer;
pub mod views;
/// Pushes to the owner's devices go out over the network: the daemon's.
#[cfg(not(target_arch = "wasm32"))]
pub mod web_push;
pub mod wrap_cache;

pub mod payments;

pub use state::AppState;
