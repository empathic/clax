//! The grant graph and its one evaluation rule.
//!
//! Every permission is a grant: an edge from a granter to a receiver that
//! carries an access. A holder (a browser session, a token, a machine)
//! starts with nothing, and what it may do is the union of what the live
//! grants reaching it convey:
//!
//! ```text
//! capabilities(instance) = ⊤
//! capabilities(x)        = ∪ { conv(g) ∩ capabilities(g.granter)  :  g live, g.receiver = x }
//! conv(g)        = g.access ∩ conv(g.parent)        (g.access when g has no parent)
//! ```
//!
//! taken as the least fixed point: `x` holds an access exactly when a path
//! of live grants leads from the instance to `x`, each conveying it. So a
//! holder no grant reaches holds nothing, a cycle no path from the
//! instance enters conveys nothing, no grant conveys more than its granter
//! holds, and a granter's loss shrinks every grant it issued without any
//! of them being rewritten.
//!
//! This module is the rule alone, over grants already read: which grants
//! are live (issued, unexpired, their holder still there) is the store's
//! to say, and it hands over only those.

use crate::rights::Rights;
use serde_json::Value;
use std::collections::BTreeMap;

/// A party of the grant graph: who gives a grant, and who holds one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Party {
    /// The install itself: every chain of grants starts at it, and it
    /// holds everything.
    Instance,
    /// The owner.
    Owner,
    /// An owner browser session, by its cookie's SHA-256 (lowercase hex).
    Browser(String),
    /// This machine's own programs, which prove themselves with the
    /// daemon token: the `clax` command and the owner's local agents.
    Machine,
    /// The Clax app's own frame, of an app the daemon runs inside.
    AppFrame,
    /// A party this build has no kind for, by the name it was stored
    /// under: it holds what its grants convey, like any other.
    Other(String),
}

impl Party {
    /// The start of every owner browser session's name.
    pub const BROWSER_PREFIX: &'static str = "browser:";

    /// The name the party is stored and journaled under.
    pub fn name(&self) -> String {
        match self {
            Party::Instance => "instance".into(),
            Party::Owner => "owner".into(),
            Party::Machine => "machine".into(),
            Party::AppFrame => "app-frame".into(),
            Party::Browser(sha256) => format!("{}{sha256}", Party::BROWSER_PREFIX),
            Party::Other(name) => name.clone(),
        }
    }

    /// The party stored under `name`.
    pub fn parse(name: &str) -> Party {
        match name {
            "instance" => Party::Instance,
            "owner" => Party::Owner,
            "machine" => Party::Machine,
            "app-frame" => Party::AppFrame,
            _ => match name.strip_prefix(Party::BROWSER_PREFIX) {
                Some(sha256) if !sha256.is_empty() => Party::Browser(sha256.into()),
                _ => Party::Other(name.into()),
            },
        }
    }
}

impl std::fmt::Display for Party {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name())
    }
}

/// What a grant carries, or a party holds: everything, or a rights array.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Capabilities {
    /// Every access type, every action, everywhere: the instance's, and
    /// what a grant of all its granter holds carries.
    All,
    /// The access objects of a rights array (none: nothing).
    Some(Rights),
}

impl Capabilities {
    /// Nothing.
    pub fn none() -> Capabilities {
        Capabilities::Some(Rights::default())
    }

    /// Whether this is nothing.
    pub fn is_none(&self) -> bool {
        matches!(self, Capabilities::Some(r) if r.is_empty())
    }

    /// Whether this is everything.
    pub fn is_all(&self) -> bool {
        matches!(self, Capabilities::All)
    }

    /// What both hold.
    pub fn intersect(&self, other: &Capabilities) -> Capabilities {
        match (self, other) {
            (Capabilities::All, x) | (x, Capabilities::All) => x.clone(),
            (Capabilities::Some(a), Capabilities::Some(b)) => Capabilities::Some(a.intersect(b)),
        }
    }

    /// What either holds.
    pub fn union(&self, other: &Capabilities) -> Capabilities {
        match (self, other) {
            (Capabilities::All, _) | (_, Capabilities::All) => Capabilities::All,
            (Capabilities::Some(a), Capabilities::Some(b)) => Capabilities::Some(a.union(b)),
        }
    }

    /// As stored: `"*"` for everything, else the rights array
    /// ([`Rights::to_json`]).
    pub fn to_json(&self) -> Value {
        match self {
            Capabilities::All => Value::String("*".into()),
            Capabilities::Some(r) => r.to_json(),
        }
    }

    /// Reads back [`Capabilities::to_json`].
    ///
    /// # Errors
    /// `invalid_rights` for anything else.
    pub fn parse(v: &Value) -> crate::Result<Capabilities> {
        match v {
            Value::String(s) if s == "*" => Ok(Capabilities::All),
            _ => Rights::parse_internal(v).map(Capabilities::Some),
        }
    }
}

/// A live grant: `granter` gives `receiver` `access`, within what the
/// grant `parent` names conveys when it has one (a grant derived from
/// another, which ends with it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    pub granter: Party,
    pub receiver: Party,
    pub access: Capabilities,
    pub parent: Option<String>,
}

/// What `holder` holds under the live grants `live`: the module's rule.
/// A grant whose parent is not among `live` conveys nothing.
pub fn capabilities(holder: &Party, live: &[Grant]) -> Capabilities {
    if *holder == Party::Instance {
        return Capabilities::All;
    }
    let conveyed: Vec<Capabilities> = live.iter().map(|g| conveys(g, live)).collect();
    let mut held: BTreeMap<&Party, Capabilities> = BTreeMap::new();
    held.insert(&Party::Instance, Capabilities::All);
    // Each round carries what is held one grant further, so after as many
    // rounds as there are grants every path from the instance is counted:
    // one that visits a party twice conveys no more than the same path
    // without the loop.
    for _ in 0..live.len() {
        let mut next = held.clone();
        for (g, conv) in live.iter().zip(&conveyed) {
            if g.receiver == Party::Instance {
                continue;
            }
            let Some(of_granter) = held.get(&g.granter) else {
                continue;
            };
            let given = conv.intersect(of_granter);
            if given.is_none() {
                continue;
            }
            let now = match next.get(&g.receiver) {
                Some(has) => has.union(&given),
                None => given,
            };
            next.insert(&g.receiver, now);
        }
        if next == held {
            break;
        }
        held = next;
    }
    held.remove(holder).unwrap_or_else(Capabilities::none)
}

/// What `g` conveys: its access within its chain of parents'. Nothing
/// when a parent is not among `live`, or the chain of parents loops.
fn conveys(g: &Grant, live: &[Grant]) -> Capabilities {
    let mut conv = g.access.clone();
    let mut at = g;
    for _ in 0..live.len() {
        let Some(parent) = &at.parent else {
            return conv;
        };
        let Some(p) = live.iter().find(|p| &p.id == parent) else {
            return Capabilities::none();
        };
        conv = conv.intersect(&p.access);
        at = p;
    }
    if at.parent.is_none() {
        conv
    } else {
        Capabilities::none()
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::rights::{PRESET_COLLABORATOR, PRESET_FULL, PRESET_READER};

    fn preset(name: &str) -> Capabilities {
        Capabilities::Some(Rights::preset(name).unwrap())
    }

    const INSTANCE: &str = "instance";

    fn grant(id: &str, granter: &str, receiver: &str, access: Capabilities) -> Grant {
        Grant {
            id: id.into(),
            granter: Party::parse(granter),
            receiver: Party::parse(receiver),
            access,
            parent: None,
        }
    }

    /// What the party named `holder` holds.
    fn held(holder: &str, live: &[Grant]) -> Capabilities {
        capabilities(&Party::parse(holder), live)
    }

    #[test]
    fn a_party_is_stored_under_its_name_and_read_back() {
        for p in [
            Party::Instance,
            Party::Owner,
            Party::Machine,
            Party::AppFrame,
            Party::Browser("5f2d".into()),
            Party::Other("machine:m1".into()),
        ] {
            assert_eq!(Party::parse(&p.name()), p);
        }
        // A browser with no session is no browser.
        assert_eq!(Party::parse("browser:"), Party::Other("browser:".into()));
    }

    #[test]
    fn a_holder_no_grant_reaches_holds_nothing() {
        assert!(held("browser", &[]).is_none());
        let live = [grant("g1", INSTANCE, "owner", Capabilities::All)];
        assert!(held("browser", &live).is_none());
        assert!(held("owner", &live).is_all());
        assert!(held(INSTANCE, &[]).is_all());
    }

    #[test]
    fn a_chain_from_the_instance_conveys_what_every_grant_on_it_does() {
        let live = [
            grant("g1", INSTANCE, "owner", Capabilities::All),
            grant("g2", "owner", "person", preset(PRESET_COLLABORATOR)),
            grant("g3", "person", "machine", Capabilities::All),
            grant("g4", "machine", "session", preset(PRESET_READER)),
        ];
        assert_eq!(held("person", &live), preset(PRESET_COLLABORATOR));
        // A grant of everything conveys what its granter holds, no more.
        assert_eq!(held("machine", &live), preset(PRESET_COLLABORATOR));
        assert_eq!(
            held("session", &live),
            preset(PRESET_READER).intersect(&preset(PRESET_COLLABORATOR))
        );
    }

    #[test]
    fn a_cycle_no_path_from_the_instance_enters_conveys_nothing() {
        let live = [
            grant("g1", "a", "b", Capabilities::All),
            grant("g2", "b", "a", Capabilities::All),
        ];
        assert!(held("a", &live).is_none());
        assert!(held("b", &live).is_none());
    }

    #[test]
    fn two_grants_to_one_holder_combine() {
        let live = [
            grant("g1", INSTANCE, "owner", Capabilities::All),
            grant("g2", "owner", "session", preset(PRESET_READER)),
            grant("g3", "owner", "session", preset(PRESET_COLLABORATOR)),
        ];
        assert_eq!(
            held("session", &live),
            preset(PRESET_READER).union(&preset(PRESET_COLLABORATOR))
        );
    }

    #[test]
    fn a_granters_loss_shrinks_what_it_gave_and_its_return_restores_it() {
        let to_browser = grant("g2", "owner", "browser", Capabilities::All);
        let with_root = [
            grant("g1", INSTANCE, "owner", Capabilities::All),
            to_browser.clone(),
        ];
        assert!(held("browser", &with_root).is_all());
        // The owner's own grant gone: the browser's grant is unchanged and
        // conveys nothing.
        assert!(held("browser", &[to_browser]).is_none());
    }

    #[test]
    fn a_derived_grant_conveys_within_its_parent_and_ends_with_it() {
        let mut child = grant("g3", "browser", "shell", Capabilities::All);
        child.parent = Some("g2".into());
        let live = [
            grant("g1", INSTANCE, "owner", Capabilities::All),
            grant("g2", "owner", "browser", preset(PRESET_READER)),
            child.clone(),
        ];
        assert_eq!(held("shell", &live), preset(PRESET_READER));
        // The parent ended: the child is among the live grants no longer
        // in effect, though its granter is still reached another way.
        let without = [
            grant("g1", INSTANCE, "owner", Capabilities::All),
            grant("g9", "owner", "browser", Capabilities::All),
            child.clone(),
        ];
        assert!(held("shell", &without).is_none());
        // A chain of parents that loops conveys nothing.
        let mut a = grant("a", INSTANCE, "x", Capabilities::All);
        a.parent = Some("b".into());
        let mut b = grant("b", INSTANCE, "x", Capabilities::All);
        b.parent = Some("a".into());
        assert!(held("x", &[a, b]).is_none());
    }

    #[test]
    fn caps_are_stored_and_read_back() {
        for c in [Capabilities::All, Capabilities::none(), preset(PRESET_FULL)] {
            assert_eq!(Capabilities::parse(&c.to_json()).unwrap(), c);
        }
        assert!(Capabilities::parse(&serde_json::json!("everything")).is_err());
    }

    /// The rule equals its definition by paths, on every graph of a small
    /// family: a holder holds exactly the union, over the simple paths of
    /// grants from the instance to it, of the intersection of what the
    /// grants on the path carry.
    #[test]
    fn the_rule_is_the_union_over_paths_from_the_instance() {
        let parties = [INSTANCE, "a", "b", "c"];
        let accesses = [
            Capabilities::All,
            preset(PRESET_READER),
            preset(PRESET_COLLABORATOR),
        ];
        // A small generator with a fixed seed: every run asks the same
        // graphs.
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..400 {
            let n = 1 + next(6);
            let live: Vec<Grant> = (0..n)
                .map(|i| {
                    grant(
                        &format!("g{i}"),
                        parties[next(parties.len())],
                        parties[1 + next(parties.len() - 1)],
                        accesses[next(accesses.len())].clone(),
                    )
                })
                .collect();
            for holder in &parties[1..] {
                let mut want = Capabilities::none();
                paths(
                    &Party::Instance,
                    &Party::parse(holder),
                    &live,
                    &mut vec![Party::Instance],
                    &Capabilities::All,
                    &mut want,
                );
                assert_eq!(held(holder, &live), want, "{holder} under {live:?}");
            }
        }
    }

    /// Adds to `out` what each simple path of `live` from `at` to `to`
    /// conveys, given `so_far` conveyed up to `at`.
    fn paths(
        at: &Party,
        to: &Party,
        live: &[Grant],
        seen: &mut Vec<Party>,
        so_far: &Capabilities,
        out: &mut Capabilities,
    ) {
        if at == to {
            *out = out.union(so_far);
            return;
        }
        for g in live.iter().filter(|g| g.granter == *at) {
            if seen.contains(&g.receiver) {
                continue;
            }
            seen.push(g.receiver.clone());
            paths(
                &g.receiver,
                to,
                live,
                seen,
                &so_far.intersect(&g.access),
                out,
            );
            seen.pop();
        }
    }
}
