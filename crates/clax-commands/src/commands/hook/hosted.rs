//! The hosted Clax instances a hook asks beside the local daemon: each one
//! the hook's harness session is registered with ([`clax_core::hosted`]),
//! for the events that hand feedback over or renew working records
//! (`stop`, `prompt`, `tool`). Each is asked on a thread of its own and
//! waited for only while the hook has time left, so one that is slow or
//! unreachable never fails a turn or holds it up: it is left out, with a
//! line in hooks.log.

use super::{Agent, Event, HookDaemon, RemoteSession, VIA, request_timeout};
use crate::client::Client;
use clax_core::Home;
use clax_core::hosted::SignIn;
use clax_core::remote::Remote;
use clax_hooks::events;
use clax_hooks::input::HookInput;
use clax_hooks::output::HookOutput;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// A hosted Clax's origin and its answer: `None` when the session is not
/// registered there.
type Answer = (String, Option<anyhow::Result<HookOutput>>);

/// The hosted Clax instances a hook asked, and their answers as they come.
pub(super) struct Asked {
    rx: mpsc::Receiver<Answer>,
    /// The origins not heard from yet.
    waiting: Vec<String>,
}

/// Asks every hosted Clax `home` is signed in to, at once: `event` of
/// `agent`'s hook, whose input is `stdin`. `None` for an event that is the
/// local daemon's alone, or a home signed in to none.
pub(super) fn ask(
    home: &Home,
    agent: Agent,
    event: Event,
    stdin: &str,
    parent_pid: u32,
    deadline: Instant,
) -> Option<Asked> {
    if !matches!(event, Event::Stop | Event::Prompt | Event::Tool) {
        return None;
    }
    let sign_ins = SignIn::all(home);
    if sign_ins.is_empty() {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    let mut waiting = Vec::new();
    for s in sign_ins {
        waiting.push(s.origin.clone());
        let (tx, stdin, remote) = (tx.clone(), stdin.to_string(), Arc::new(s.remote(home)));
        std::thread::spawn(move || {
            let input = HookInput::parse(&stdin);
            let answer = answer(remote, agent, event, &input, parent_pid, deadline);
            let _ = tx.send((s.origin, answer));
        });
    }
    Some(Asked { rx, waiting })
}

/// What the hosted Clax `remote` answers `event`; `None` when this harness
/// session holds no credential there.
fn answer(
    remote: Arc<Remote>,
    agent: Agent,
    event: Event,
    input: &HookInput,
    parent_pid: u32,
    deadline: Instant,
) -> Option<anyhow::Result<HookOutput>> {
    let harness = agent.harness();
    let session = RemoteSession::new(remote.sessions.clone(), harness, input, parent_pid);
    if !matches!(session.current(), Ok(Some(_))) {
        return None;
    }
    let client = Client::for_remote(remote)
        .agent_channel()
        .with_timeout(request_timeout(agent, event, |k| std::env::var(k).ok()))
        .with_via(VIA);
    let daemon = HookDaemon::new(&client, event, input, agent, parent_pid, deadline);
    Some(match event {
        Event::Stop => events::stop_with(
            harness,
            input,
            &daemon,
            None,
            input.background_work(harness),
        ),
        Event::Prompt => events::prompt_with(
            harness,
            input,
            &daemon,
            !matches!(agent, Agent::Antigravity),
        ),
        _ => events::tool(harness, input, &daemon),
    })
}

impl Asked {
    /// The outputs of those that answered while `time_left` said the hook
    /// had time to wait, and each one left out, with why: it failed, or
    /// had not answered when the time ran out.
    pub(super) fn gather(
        mut self,
        time_left: impl Fn() -> Duration,
    ) -> (Vec<HookOutput>, Vec<(String, String)>) {
        let (mut outputs, mut left_out) = (Vec::new(), Vec::new());
        while !self.waiting.is_empty() {
            let Ok((origin, answer)) = self.rx.recv_timeout(time_left()) else {
                break;
            };
            self.waiting.retain(|o| *o != origin);
            match answer {
                Some(Ok(out)) => outputs.push(out),
                Some(Err(e)) => left_out.push((origin, format!("{e:#}"))),
                None => {}
            }
        }
        left_out.extend(
            self.waiting
                .drain(..)
                .map(|origin| (origin, "no answer in time".to_string())),
        );
        (outputs, left_out)
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    fn asked(waiting: &[&str]) -> (mpsc::Sender<Answer>, Asked) {
        let (tx, rx) = mpsc::channel();
        let waiting = waiting.iter().map(|o| o.to_string()).collect();
        (tx, Asked { rx, waiting })
    }

    /// A hook with no time left gives up on a hosted Clax that has not
    /// answered, keeps what the others said, and names each one left out.
    #[test]
    fn a_hosted_clax_that_has_not_answered_in_time_is_left_out() {
        let (tx, a) = asked(&[
            "https://slow.example",
            "https://clax.dev",
            "https://down.example",
        ]);
        tx.send((
            "https://clax.dev".into(),
            Some(Ok(HookOutput::block("a comment"))),
        ))
        .unwrap();
        tx.send((
            "https://down.example".into(),
            Some(Err(anyhow::anyhow!("unreachable: connection refused"))),
        ))
        .unwrap();
        let (outputs, left_out) = a.gather(|| Duration::ZERO);
        assert_eq!(outputs, [HookOutput::block("a comment")]);
        assert_eq!(
            left_out,
            [
                (
                    "https://down.example".to_string(),
                    "unreachable: connection refused".to_string()
                ),
                (
                    "https://slow.example".to_string(),
                    "no answer in time".to_string()
                ),
            ]
        );
    }

    /// One the session is not registered with says nothing and is not an
    /// error; once every one has answered, nothing more is waited for.
    #[test]
    fn a_hosted_clax_the_session_is_not_registered_with_is_no_failure() {
        let (tx, a) = asked(&["https://clax.dev", "https://other.example"]);
        tx.send(("https://other.example".into(), None)).unwrap();
        tx.send(("https://clax.dev".into(), Some(Ok(HookOutput::none()))))
            .unwrap();
        let asks = std::cell::Cell::new(0);
        let (outputs, left_out) = a.gather(|| {
            asks.set(asks.get() + 1);
            Duration::from_secs(3600)
        });
        assert_eq!(outputs, [HookOutput::none()]);
        assert!(left_out.is_empty(), "{left_out:?}");
        assert_eq!(asks.get(), 2);
    }
}
