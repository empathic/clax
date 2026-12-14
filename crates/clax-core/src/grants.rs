//! The grant graph and its one evaluation rule.
//!
//! Every permission is a grant: an edge from a granter to a grantee that
//! carries an access. A holder (a browser session, a token, a machine)
//! starts with nothing, and what it may do is the union of what the live
//! grants reaching it convey:
//!
//! ```text
//! caps(instance) = ⊤
//! caps(x)        = ∪ { conv(g) ∩ caps(g.granter)  :  g live, g.grantee = x }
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
            Party::Browser(sha256) => format!("{}{sha256}", Party::BROWSER_PREFIX),
            Party::Other(name) => name.clone(),
        }
    }

    /// The party stored under `name`.
    pub fn parse(name: &str) -> Party {
        match name {
            "instance" => Party::Instance,
            "owner" => Party::Owner,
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
pub enum Caps {
    /// Every access type, every action, everywhere: the instance's, and
    /// what a grant of all its granter holds carries.
    All,
    /// The access objects of a rights array (none: nothing).
    Some(Rights),
}

impl Caps {
    /// Nothing.
    pub fn none() -> Caps {
        Caps::Some(Rights::default())
    }

    /// Whether this is nothing.
    pub fn is_none(&self) -> bool {
        matches!(self, Caps::Some(r) if r.is_empty())
    }

    /// Whether this is everything.
    pub fn is_all(&self) -> bool {
        matches!(self, Caps::All)
    }

    /// What both hold.
    pub fn intersect(&self, other: &Caps) -> Caps {
        match (self, other) {
            (Caps::All, x) | (x, Caps::All) => x.clone(),
            (Caps::Some(a), Caps::Some(b)) => Caps::Some(a.intersect(b)),
        }
    }

    /// What either holds.
    pub fn union(&self, other: &Caps) -> Caps {
        match (self, other) {
            (Caps::All, _) | (_, Caps::All) => Caps::All,
            (Caps::Some(a), Caps::Some(b)) => Caps::Some(a.union(b)),
        }
    }

    /// As stored: `"*"` for everything, else the rights array
    /// ([`Rights::to_json`]).
    pub fn to_json(&self) -> Value {
        match self {
            Caps::All => Value::String("*".into()),
            Caps::Some(r) => r.to_json(),
        }
    }

    /// Reads back [`Caps::to_json`].
    ///
    /// # Errors
    /// `invalid_rights` for anything else.
    pub fn parse(v: &Value) -> crate::Result<Caps> {
        match v {
            Value::String(s) if s == "*" => Ok(Caps::All),
            _ => Rights::parse_internal(v).map(Caps::Some),
        }
    }
}

/// A live grant: `granter` gives `grantee` `access`, within what the
/// grant `parent` names conveys when it has one (a grant derived from
/// another, which ends with it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    pub id: String,
    pub granter: Party,
    pub grantee: Party,
    pub access: Caps,
    pub parent: Option<String>,
}

/// What `holder` holds under the live grants `live`: the module's rule.
/// A grant whose parent is not among `live` conveys nothing.
pub fn caps(holder: &Party, live: &[Grant]) -> Caps {
    if *holder == Party::Instance {
        return Caps::All;
    }
    let conveyed: Vec<Caps> = live.iter().map(|g| conveys(g, live)).collect();
    let mut held: BTreeMap<&Party, Caps> = BTreeMap::new();
    held.insert(&Party::Instance, Caps::All);
    // Each round carries what is held one grant further, so after as many
    // rounds as there are grants every path from the instance is counted:
    // one that visits a party twice conveys no more than the same path
    // without the loop.
    for _ in 0..live.len() {
        let mut next = held.clone();
        for (g, conv) in live.iter().zip(&conveyed) {
            if g.grantee == Party::Instance {
                continue;
            }
            let Some(of_granter) = held.get(&g.granter) else {
                continue;
            };
            let given = conv.intersect(of_granter);
            if given.is_none() {
                continue;
            }
            let now = match next.get(&g.grantee) {
                Some(has) => has.union(&given),
                None => given,
            };
            next.insert(&g.grantee, now);
        }
        if next == held {
            break;
        }
        held = next;
    }
    held.remove(holder).unwrap_or_else(Caps::none)
}

/// What `g` conveys: its access within its chain of parents'. Nothing
/// when a parent is not among `live`, or the chain of parents loops.
fn conveys(g: &Grant, live: &[Grant]) -> Caps {
    let mut conv = g.access.clone();
    let mut at = g;
    for _ in 0..live.len() {
        let Some(parent) = &at.parent else {
            return conv;
        };
        let Some(p) = live.iter().find(|p| &p.id == parent) else {
            return Caps::none();
        };
        conv = conv.intersect(&p.access);
        at = p;
    }
    if at.parent.is_none() {
        conv
    } else {
        Caps::none()
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::rights::{PRESET_COLLABORATOR, PRESET_FULL, PRESET_READER};

    fn preset(name: &str) -> Caps {
        Caps::Some(Rights::preset(name).unwrap())
    }

    const INSTANCE: &str = "instance";

    fn grant(id: &str, granter: &str, grantee: &str, access: Caps) -> Grant {
        Grant {
            id: id.into(),
            granter: Party::parse(granter),
            grantee: Party::parse(grantee),
            access,
            parent: None,
        }
    }

    /// What the party named `holder` holds.
    fn held(holder: &str, live: &[Grant]) -> Caps {
        caps(&Party::parse(holder), live)
    }

    #[test]
    fn a_party_is_stored_under_its_name_and_read_back() {
        for p in [
            Party::Instance,
            Party::Owner,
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
        let live = [grant("g1", INSTANCE, "owner", Caps::All)];
        assert!(held("browser", &live).is_none());
        assert!(held("owner", &live).is_all());
        assert!(held(INSTANCE, &[]).is_all());
    }

    #[test]
    fn a_chain_from_the_instance_conveys_what_every_grant_on_it_does() {
        let live = [
            grant("g1", INSTANCE, "owner", Caps::All),
            grant("g2", "owner", "person", preset(PRESET_COLLABORATOR)),
            grant("g3", "person", "machine", Caps::All),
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
            grant("g1", "a", "b", Caps::All),
            grant("g2", "b", "a", Caps::All),
        ];
        assert!(held("a", &live).is_none());
        assert!(held("b", &live).is_none());
    }

    #[test]
    fn two_grants_to_one_holder_combine() {
        let live = [
            grant("g1", INSTANCE, "owner", Caps::All),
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
        let to_browser = grant("g2", "owner", "browser", Caps::All);
        let with_root = [
            grant("g1", INSTANCE, "owner", Caps::All),
            to_browser.clone(),
        ];
        assert!(held("browser", &with_root).is_all());
        // The owner's own grant gone: the browser's grant is unchanged and
        // conveys nothing.
        assert!(held("browser", &[to_browser]).is_none());
    }

    #[test]
    fn a_derived_grant_conveys_within_its_parent_and_ends_with_it() {
        let mut child = grant("g3", "browser", "shell", Caps::All);
        child.parent = Some("g2".into());
        let live = [
            grant("g1", INSTANCE, "owner", Caps::All),
            grant("g2", "owner", "browser", preset(PRESET_READER)),
            child.clone(),
        ];
        assert_eq!(held("shell", &live), preset(PRESET_READER));
        // The parent ended: the child is among the live grants no longer
        // in effect, though its granter is still reached another way.
        let without = [
            grant("g1", INSTANCE, "owner", Caps::All),
            grant("g9", "owner", "browser", Caps::All),
            child.clone(),
        ];
        assert!(held("shell", &without).is_none());
        // A chain of parents that loops conveys nothing.
        let mut a = grant("a", INSTANCE, "x", Caps::All);
        a.parent = Some("b".into());
        let mut b = grant("b", INSTANCE, "x", Caps::All);
        b.parent = Some("a".into());
        assert!(held("x", &[a, b]).is_none());
    }

    #[test]
    fn caps_are_stored_and_read_back() {
        for c in [Caps::All, Caps::none(), preset(PRESET_FULL)] {
            assert_eq!(Caps::parse(&c.to_json()).unwrap(), c);
        }
        assert!(Caps::parse(&serde_json::json!("everything")).is_err());
    }

    /// The rule equals its definition by paths, on every graph of a small
    /// family: a holder holds exactly the union, over the simple paths of
    /// grants from the instance to it, of the intersection of what the
    /// grants on the path carry.
    #[test]
    fn the_rule_is_the_union_over_paths_from_the_instance() {
        let parties = [INSTANCE, "a", "b", "c"];
        let accesses = [
            Caps::All,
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
                let mut want = Caps::none();
                paths(
                    &Party::Instance,
                    &Party::parse(holder),
                    &live,
                    &mut vec![Party::Instance],
                    &Caps::All,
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
        so_far: &Caps,
        out: &mut Caps,
    ) {
        if at == to {
            *out = out.union(so_far);
            return;
        }
        for g in live.iter().filter(|g| g.granter == *at) {
            if seen.contains(&g.grantee) {
                continue;
            }
            seen.push(g.grantee.clone());
            paths(
                &g.grantee,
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
