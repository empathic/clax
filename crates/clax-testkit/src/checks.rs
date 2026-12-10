//! A check of proposed versions for tests (`clax_core::checks`): registered
//! as `fake`, it is due on every proposal that holds [`VERDICT`], and decides
//! what that file says, read from the proposal:
//!
//! - `pass`, `fail`, anything else `inconclusive`;
//! - `slow`: waits until the test lets one run go ([`FakeCheck::release`]),
//!   then passes, so its candidate is settled after the publish answered
//!   (with `Prefer: respond-async`) or while it waits.
//!
//! Each run costs [`FakeCheck::cost`] of a cost line when one is set.

use clax_core::Result;
use clax_core::checks::{Check, Cost, Decided, Due, Outcome, Proposal, Started};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

/// The file whose text decides a proposal ([module docs](self)).
pub const VERDICT: &str = "verdict.txt";

/// The check ([module docs](self)).
pub struct FakeCheck {
    gate: tokio::sync::Semaphore,
    cost: Mutex<Option<Cost>>,
    runs: Mutex<Vec<String>>,
}

impl FakeCheck {
    /// A new check, registered on `store`.
    pub fn register(store: &clax_store::Store) -> Arc<FakeCheck> {
        let check = Arc::new(FakeCheck {
            gate: tokio::sync::Semaphore::new(0),
            cost: Mutex::new(None),
            runs: Mutex::new(Vec::new()),
        });
        store.register_check(check.clone());
        check
    }

    /// Lets one `slow` run go.
    pub fn release(&self) {
        self.gate.add_permits(1);
    }

    /// Each run from now costs `qty` of cost line `line`.
    pub fn cost(&self, line: &str, qty: i64) {
        *self.cost.lock().unwrap() = Some(Cost {
            line: line.to_string(),
            qty,
        });
    }

    /// The verdicts it ran on, in order.
    pub fn runs(&self) -> Vec<String> {
        self.runs.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Check for FakeCheck {
    fn registrant(&self) -> &str {
        "fake"
    }

    async fn due(&self, proposal: &Proposal<'_>) -> Result<Vec<Due>> {
        Ok(if proposal.files.contains_key(VERDICT) {
            vec![Due {
                what: "verdict".into(),
                detail: json!({"base": proposal.base}),
            }]
        } else {
            Vec::new()
        })
    }

    async fn run(
        &self,
        proposal: &Proposal<'_>,
        _what: &str,
        detail: &Value,
        _started: Started,
    ) -> Result<Decided> {
        let said = proposal.reader.read(VERDICT).await?.unwrap_or_default();
        let said = String::from_utf8_lossy(&said).trim().to_string();
        self.runs.lock().unwrap().push(said.clone());
        if said == "slow" {
            // A closed gate never opens: the test is ending.
            if let Ok(p) = self.gate.acquire().await {
                p.forget();
            }
        }
        let outcome = match said.as_str() {
            "pass" | "slow" => Outcome::Passed,
            "fail" => Outcome::Failed,
            _ => Outcome::Inconclusive,
        };
        Ok(Decided {
            outcome,
            detail: json!({"said": said, "base": detail["base"]}),
            cost: self.cost.lock().unwrap().clone().into_iter().collect(),
        })
    }
}
