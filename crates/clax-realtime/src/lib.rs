//! The daemon's in-memory delivery: the event-stream hub (`stream`), rooms
//! (`room`), presence, the Codex push (`push`), agent working records
//! (`working`), feedback waiters and fan-out (`feedback`), question waiters
//! (`questions`), the live-page IDs (`live`), the wait of a call-ID report
//! for its tool call (`call_ids`), the instance's events relayed to a
//! clax's own hub (`relay`), and the hosted sessions open streams and
//! sockets hold, ended when they stop reading (`session_ends`). It holds
//! no HTTP types and no `AppState`: the routes and their views reach it
//! through the daemon's state.

pub mod call_ids;
pub mod drafts;
pub mod feedback;
pub mod git_remotes;
pub mod linked;
pub mod live;
pub mod live_layers;
pub mod presence;
pub mod push;
pub mod questions;
pub mod relay;
pub mod room;
pub mod seats;
pub mod session_ends;
pub mod stream;
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod test_util;
pub mod working;
