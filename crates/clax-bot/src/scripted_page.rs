//! Who answers a run's calls of the operations a pack gives the open page
//! (the Pack API reference, 2.1 and 7.7): [`PageAnswers`], the seam a
//! pack binding's provider hands such a call to, and [`ScriptedPage`], an
//! eval's: the case's `page` script, so a trial never sends to a real
//! page.
//!
//! # How the script answers
//!
//! As the reference's 7.7 says: an entry whose `args` equal the call's
//! arguments (as `Operation::check_args` gives them back, by exact JSON
//! equality, 7.4) answers it; else the entries of the call's operation
//! that give no `args` answer its calls in order, the first such call the
//! first entry; a call no entry answers ends `unavailable`. An entry
//! answers its `answer`, or fails with its `error` code.
//!
//! "In order" is counted from the run's journal, not from memory, so a
//! step made again, a parked run and a restarted daemon count alike: a
//! call's place in the order is the number of the run's earlier calls of
//! the same operation (by step, then place, before this call's) that no
//! entry with `args` answered. An earlier call is told to be one an entry
//! with `args` answered by its arguments' hash, which the journal keeps
//! (`clax_store::bot_runs::args_hash` of the arguments the script passed),
//! against the hash of each such entry's `args`, and of each shorter form
//! a script that left its trailing optional arguments out passes.
//!
//! A scripted answer is journaled by the core with the call (it writes
//! nothing), so a call made again is answered from its row and the script
//! is not asked twice. Before it answers, the library's gate is asked as
//! for a library call: a pack hash no version of the clax carries is
//! `forbidden`.

use crate::host::NOTICE_SEQ;
use crate::surface::{Answer, Call, StepCx};
use clax_bot_sandbox::{HostError, MaybeSendSync};
use clax_pack::{PageAnswer, PageReply, json_equal};
use clax_pack_run::Gate;
use clax_store::bot_runs::args_hash;
use serde_json::Value;

/// Who answers a run's call of an operation the open page answers, for
/// one pack binding. The daemon's page broker (the open page) and an
/// eval's script ([`ScriptedPage`]) are two answerers of it.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait PageAnswers: MaybeSendSync {
    /// The answer of `call` (`<pack>.<name>`), in the step `cx`, after the
    /// library's `gate` (the person reaches the clax, the pinned hash is
    /// still approved). The core answered a replayed call already:
    /// `call.replay` is `None`.
    async fn answer(&self, cx: &StepCx<'_>, call: &Call<'_>, gate: &dyn Gate) -> Answer;
}

/// An eval case's `page` script as the answerer of a trial's page calls
/// (the [module docs](self)).
pub struct ScriptedPage {
    entries: Vec<PageAnswer>,
}

impl ScriptedPage {
    #[must_use]
    pub fn new(entries: Vec<PageAnswer>) -> ScriptedPage {
        ScriptedPage { entries }
    }

    /// The entry that answers a call of `op` with the checked `args`,
    /// `earlier` being the hashes of the arguments of the run's earlier
    /// calls of `op`, in order; `None` when none does.
    #[must_use]
    pub fn entry_for(&self, op: &str, args: &[Value], earlier: &[String]) -> Option<&PageAnswer> {
        let of_op = || self.entries.iter().filter(move |e| e.op == op);
        let call = Value::Array(args.to_vec());
        if let Some(e) = of_op().find(|e| {
            e.args
                .as_ref()
                .is_some_and(|a| json_equal(&Value::Array(a.clone()), &call))
        }) {
            return Some(e);
        }
        // A script that left a trailing optional argument out passed fewer
        // arguments than the entry's (one per parameter, `null` for one
        // left out): each such shorter form is the entry's too.
        let mut by_args: Vec<String> = Vec::new();
        for a in of_op().filter_map(|e| e.args.as_ref()) {
            let mut a = a.clone();
            loop {
                by_args.push(args_hash(&Value::Array(a.clone())));
                if a.last() != Some(&Value::Null) {
                    break;
                }
                a.pop();
            }
        }
        let before = earlier.iter().filter(|h| !by_args.contains(h)).count();
        of_op().filter(|e| e.args.is_none()).nth(before)
    }

    /// What `entry` answers.
    fn reply(op: &str, entry: Option<&PageAnswer>) -> Answer {
        match entry.map(|e| &e.reply) {
            Some(PageReply::Answer(v)) => Answer::of(Ok(v.clone())),
            Some(PageReply::Error(code)) => Answer::of(Err(HostError::new(
                code.clone(),
                format!("clax.{op}: the page answered {code}"),
            ))),
            None => Answer::refused(HostError::new(
                "unavailable",
                format!("clax.{op}: no open page answers this call in this eval. Nothing happened"),
            )),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl PageAnswers for ScriptedPage {
    async fn answer(&self, cx: &StepCx<'_>, call: &Call<'_>, gate: &dyn Gate) -> Answer {
        if let Err(e) = gate.check(false).await {
            return if e.retryable {
                Answer::unwritten(e)
            } else {
                Answer::refused(e)
            };
        }
        let here = (call.place.step, call.place.seq);
        let earlier = match cx.claim.store().bot_call_ops(cx.claim.run_id(), NOTICE_SEQ) {
            Ok(rows) => rows
                .into_iter()
                .filter(|r| r.op == call.op && (r.step, r.seq) < here)
                .map(|r| r.args_hash)
                .collect::<Vec<_>>(),
            Err(e) => {
                return Answer::unwritten(
                    HostError::new(
                        "unavailable",
                        format!("the run's journal could not be read: {e}"),
                    )
                    .retryable(),
                );
            }
        };
        ScriptedPage::reply(call.op, self.entry_for(call.op, call.args, &earlier))
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(op: &str, args: Option<Value>, answer: Value) -> PageAnswer {
        PageAnswer {
            op: op.into(),
            args: args.map(|a| a.as_array().unwrap().clone()),
            reply: PageReply::Answer(answer),
        }
    }

    fn page() -> ScriptedPage {
        ScriptedPage::new(vec![
            entry("board.selection", None, json!(["c1"])),
            entry("board.ask", Some(json!(["Move?", null])), json!("yes")),
            entry("board.selection", None, json!([])),
            entry("board.ask", None, json!("first")),
            PageAnswer {
                op: "board.ask".into(),
                args: None,
                reply: PageReply::Error("declined".into()),
            },
        ])
    }

    fn hash(v: Value) -> String {
        args_hash(&v)
    }

    #[test]
    fn calls_are_answered_in_order_among_the_entries_without_args() {
        let p = page();
        let at = |n: usize| {
            let earlier = vec![hash(json!([])); n];
            p.entry_for("board.selection", &[], &earlier)
                .map(|e| e.reply.clone())
        };
        assert_eq!(at(0), Some(PageReply::Answer(json!(["c1"]))));
        assert_eq!(at(1), Some(PageReply::Answer(json!([]))));
        assert_eq!(at(2), None, "past the script: unavailable");
    }

    #[test]
    fn an_entry_with_args_answers_its_arguments_and_is_not_counted_in_order() {
        let p = page();
        // Passed with its optional argument left out, as a script does.
        let matched = hash(json!(["Move?"]));
        // By its arguments, whenever.
        let e = p
            .entry_for("board.ask", &[json!("Move?"), Value::Null], &[])
            .unwrap();
        assert_eq!(e.reply, PageReply::Answer(json!("yes")));
        // Other arguments take the entries without args in order; the
        // earlier call answered by args is not counted.
        let e = p
            .entry_for(
                "board.ask",
                &[json!("Other?"), Value::Null],
                std::slice::from_ref(&matched),
            )
            .unwrap();
        assert_eq!(e.reply, PageReply::Answer(json!("first")));
        let e = p
            .entry_for(
                "board.ask",
                &[json!("Again?"), Value::Null],
                &[matched, hash(json!(["Other?"]))],
            )
            .unwrap();
        assert_eq!(e.reply, PageReply::Error("declined".into()));
        // An operation the script does not name has no entry.
        assert!(p.entry_for("board.cards", &[], &[]).is_none());
    }

    #[test]
    fn a_reply_is_an_answer_an_error_or_unavailable() {
        let a = ScriptedPage::reply("board.selection", Some(&entry("x", None, json!([1]))));
        assert_eq!(a.result().as_ref().ok(), Some(&json!([1])));
        let e = ScriptedPage::reply(
            "board.ask",
            Some(&PageAnswer {
                op: "board.ask".into(),
                args: None,
                reply: PageReply::Error("declined".into()),
            }),
        );
        assert_eq!(e.result().as_ref().unwrap_err().code, "declined");
        let none = ScriptedPage::reply("board.ask", None);
        let err = none.result().as_ref().unwrap_err();
        assert_eq!((err.code.as_str(), err.retryable), ("unavailable", false));
    }
}
