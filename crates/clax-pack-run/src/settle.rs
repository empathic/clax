//! How a library call settles (the Pack API reference, section 8.8).

use crate::call::{LibraryCall, LibraryEnd};
use clax_bot_sandbox::{ErrorKind, HostError, ScriptOutcome};
use clax_surface::wire::{CODE_INVALID_RESULT, CODE_UNAVAILABLE, CODE_UNKNOWN_OUTCOME, CORE_CODES};
use serde_json::Value;

/// The code of a library call that failed in the library: it threw
/// something that is not a host error, could not compile, returned what
/// has no JSON, or ran out of CPU, memory or calls. The code Clax's run
/// loop gives a provider that answered what it may not
/// (`clax_bot::surface::CODE_PROVIDER_ERROR`), one of `CORE_CODES`.
pub const CODE_PROVIDER_ERROR: &str = "provider_error";

/// The most bytes of the message a library call settles with (section
/// 8.7), as a host's message is cut (`HubLimits::message_bytes`'s
/// default in clax-bot).
pub const MESSAGE_BYTES: usize = 4 << 10;

/// `message` cut to at most [`MESSAGE_BYTES`] bytes, on a character's
/// boundary.
#[must_use]
pub fn cut(message: &str) -> String {
    if message.len() <= MESSAGE_BYTES {
        return message.to_string();
    }
    let mut end = MESSAGE_BYTES;
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message[..end].to_string()
}

/// What the host learnt that settles a call whatever the library did.
pub(crate) struct HostEnd {
    /// An inner call differed from its row.
    pub diverged: Option<HostError>,
    /// The gate, the journal or the store failed.
    pub broken: Option<HostError>,
    /// A batch of the call's tree reached the store (or a row says one
    /// may have).
    pub landed: bool,
    /// The call is an earlier attempt's, made again ([`crate::Tree::began`]):
    /// a write of it may have landed then, before this attempt reached it.
    pub begun: bool,
    /// The messages of the dependency calls that failed `provider_error`.
    pub failed_below: Vec<String>,
    /// The limit the call's tree ran out of (section 8.10), and why.
    pub exhausted: Option<(ErrorKind, String)>,
}

/// How the run `outcome` of `call` settles, given what its host learnt.
pub(crate) fn settle(
    call: &LibraryCall<'_>,
    outcome: &ScriptOutcome,
    host: HostEnd,
) -> (Result<Value, HostError>, LibraryEnd) {
    let (settled, end) = judge(call, outcome, host);
    let settled = settled.map_err(|e| HostError {
        message: cut(&e.message),
        ..e
    });
    (settled, end)
}

fn judge(
    call: &LibraryCall<'_>,
    outcome: &ScriptOutcome,
    host: HostEnd,
) -> (Result<Value, HostError>, LibraryEnd) {
    let pack = &call.pack.name;
    let dotted = format!("{pack}.{}", call.op);
    if let Some(e) = host.diverged {
        return (Err(e), LibraryEnd::Diverged);
    }
    if let Some(e) = host.broken {
        // After the batch reached the store, a call made afresh could
        // write a second time: nothing a caller may retry.
        if host.landed {
            return (
                Err(HostError::new(
                    CODE_UNKNOWN_OUTCOME,
                    format!(
                        "clax.{dotted}: its library's write was sent to the store and the call stopped before its outcome was recorded ({}). It may have taken effect",
                        e.message
                    ),
                )),
                LibraryEnd::Interrupted,
            );
        }
        return (
            Err(HostError::new(CODE_UNAVAILABLE, e.message).retryable()),
            LibraryEnd::Unavailable,
        );
    }
    let provider = |m: String| Err(HostError::new(CODE_PROVIDER_ERROR, m));
    let failed = |m: &str| format!("{dotted} failed in {pack}/lib.js: {m}");
    // A write of the tree may have landed, in this attempt or in the
    // earlier one this attempt makes again: a stop that is not the
    // library's own answer (running out, a cancel) leaves the outcome
    // unknown, never "nothing written".
    let interrupted = |why: &str| {
        (
            Err(HostError::new(
                CODE_UNKNOWN_OUTCOME,
                format!(
                    "clax.{dotted}: {why} after its library's write may have reached the store. It may have taken effect"
                ),
            )),
            LibraryEnd::Interrupted,
        )
    };
    let wrote = host.landed || host.begun;
    // The tree ran out, here or below: as a library that runs out of its
    // own limit ends, whatever the library did then.
    if let Some((kind, message)) = host.exhausted {
        if host.begun {
            return interrupted(&format!("the call made again ran out ({message})"));
        }
        return (provider(failed(&message)), LibraryEnd::OutOfCompute(kind));
    }
    if let Some(error) = &outcome.error {
        match error.kind {
            ErrorKind::Cancelled if wrote => return interrupted("the run was cancelled"),
            ErrorKind::CpuLimit | ErrorKind::MemoryLimit | ErrorKind::CallLimit if host.begun => {
                return interrupted(&format!("the call made again ran out ({})", error.message));
            }
            _ => {}
        }
    }
    let Some(operation) = call.pack.surface.operation(&dotted) else {
        return (
            provider(format!("{dotted} is no operation of the pack")),
            LibraryEnd::Refused,
        );
    };
    let invalid = |m: String| Err(HostError::new(CODE_INVALID_RESULT, m));
    let Some(error) = &outcome.error else {
        // No value with no error: `undefined`, a function or a symbol, or
        // no `return`.
        let value = outcome.value.clone().unwrap_or(Value::Null);
        let settled = match operation.check_result(&value) {
            Ok(()) => Ok(value),
            Err(e) => invalid(format!(
                "the library returned a value {dotted}'s result type refuses: {}",
                e.message
            )),
        };
        return (settled, LibraryEnd::Returned);
    };
    match error.kind {
        ErrorKind::ResultTooLarge => (
            invalid(format!(
                "the library returned a value over the result limit: {}",
                error.message
            )),
            LibraryEnd::Returned,
        ),
        ErrorKind::HostError if error.code.is_some() => {
            let code = error.code.as_deref().unwrap_or_default();
            // The prelude reports a host error as `HostError <code>:
            // <message>`; the library's message is what follows.
            let prefix = format!("HostError {code}: ");
            let message = error
                .message
                .strip_prefix(&prefix)
                .unwrap_or(&error.message)
                .to_string();
            let settled = if code == "conflict" || code == "forbidden" {
                Err(HostError::new(code, message))
            } else if code == CODE_PROVIDER_ERROR && host.failed_below.contains(&message) {
                // A dependency's failure the library did not catch is its
                // own failure (8.8, 8.10), not a code it minted.
                provider(failed(&format!(
                    "a call of another pack's library failed: {message}"
                )))
            } else if CORE_CODES.contains(&code) {
                invalid(format!(
                    "the library threw `{code}`, a code only Clax's core gives: {message}"
                ))
            } else if code == CODE_UNAVAILABLE {
                invalid(format!(
                    "the library threw `{code}`, which a library never is: {message}"
                ))
            } else if operation.op.throws.iter().any(|t| t == code) {
                Err(HostError::new(code, message))
            } else {
                invalid(format!(
                    "the library threw `{code}`, which {dotted} does not declare: {message}"
                ))
            };
            (settled, LibraryEnd::Threw)
        }
        ErrorKind::Unavailable => (
            Err(HostError::new(
                CODE_UNAVAILABLE,
                format!("{dotted} was not run: {}", error.message),
            )
            .retryable()),
            LibraryEnd::Unavailable,
        ),
        ErrorKind::Cancelled => (
            Err(HostError::new(
                clax_bot_sandbox::CODE_CANCELLED,
                format!("{dotted} was cancelled"),
            )),
            LibraryEnd::Cancelled,
        ),
        ErrorKind::CpuLimit | ErrorKind::MemoryLimit | ErrorKind::CallLimit => (
            provider(failed(&error.message)),
            LibraryEnd::OutOfCompute(error.kind),
        ),
        ErrorKind::InvalidOps | ErrorKind::InvalidLimits | ErrorKind::Parked => {
            (provider(failed(&error.message)), LibraryEnd::Refused)
        }
        ErrorKind::Thrown | ErrorKind::Syntax | ErrorKind::HostError => {
            (provider(failed(&error.message)), LibraryEnd::Threw)
        }
    }
}
