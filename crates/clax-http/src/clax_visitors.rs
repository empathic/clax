//! Transitional: the visitors of a clax's site known by a cookie the
//! instance's own keys minted, before each clax had keys of its own.
//!
//! Remove this module, its call in [`crate::site_access::site_access_layer`],
//! the Worker's [`TOLD_HEADER`] and its visitor keys in
//! `GET /_internal/worker-facts`, and the store's `clax_visitor_bridge`
//! once every such cookie has expired: [`crate::site_access::VISITOR_MAX_AGE_S`]
//! (a year) after the deploy that gave each clax its own keys
//! ([`crate::site_access::VisitorKeys::of_clax`]).
//!
//! A clax's own server holds its artifact's keys alone, so it cannot check
//! a cookie the instance's keys minted. The Worker can: it learns the
//! instance's visitor keys once per isolate (`GET /_internal/worker-facts`,
//! held in that isolate's memory alone) and decides, for a site request
//! with a visitor cookie, what it tells the clax's server ([`worker_told`],
//! sent in [`TOLD_HEADER`], which the Worker removes from every request a
//! client sends): the visitor ID an earlier cookie stood for on that
//! artifact's site, computed as the instance computed it
//! ([`crate::site_access::visitor_id`] under the instance's keys), or that
//! it could not check the cookie (it does not know the keys yet). The
//! instance is asked nothing per request.
//!
//! The clax's server ([`earlier`]) takes the visitor ID it is told for a
//! cookie its own keys refuse: that visitor keeps their ID, their documents
//! under `data/users/<visitor ID>/` and their cookie, which is not
//! replaced; and it keeps the ID in its store by the secret's SHA-256
//! (`Store::clax_visitor_keep`). That bridge row is what serves an earlier
//! visitor when the Worker could not check their cookie: one kept is known
//! by it; one not kept is answered 502 `instance_unreachable`, never given a
//! new identity, and the Worker asks again at a later request. A cookie the
//! Worker says nothing of is no earlier visitor's: a new visitor's, as on
//! any site, and a fresh cookie is minted in its place.

use crate::error::ApiError;
use crate::site_access::{VisitorKeys, visitor_id, visitor_secret_form, visitor_secret_ok};
use crate::state::AppState;
use clax_core::ArtifactId;

/// The header the Worker tells a clax's server what it found of a site
/// request's visitor cookie in ([`Told`]). The Worker removes it from
/// every request a client sends.
pub const TOLD_HEADER: &str = "x-clax-earlier-visitor";

/// [`TOLD_HEADER`]'s value when the Worker could not check the cookie.
const UNCHECKED: &str = "unchecked";

/// What the Worker told a clax's server of a site request's visitor
/// cookie ([`worker_told`]); a request extension on that server, never
/// made from a client's header but by the Worker's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// The instance's keys minted it: the visitor ID it stood for on the
    /// site's artifact.
    Earlier(String),
    /// The Worker does not know the instance's keys yet: it did not check.
    Unchecked,
}

impl Told {
    /// As [`TOLD_HEADER`] carries it.
    pub fn header_value(&self) -> &str {
        match self {
            Told::Earlier(id) => id,
            Told::Unchecked => UNCHECKED,
        }
    }

    /// [`TOLD_HEADER`]'s value `v`; `None` for anything else.
    pub fn parse(v: &str) -> Option<Told> {
        if v == UNCHECKED {
            Some(Told::Unchecked)
        } else if visitor_id_form(v) {
            Some(Told::Earlier(v.to_string()))
        } else {
            None
        }
    }
}

/// Whether `v` has a visitor ID's form ([`visitor_id`]): `v_` and 22
/// lowercase hex digits.
fn visitor_id_form(v: &str) -> bool {
    v.strip_prefix("v_")
        .is_some_and(|h| h.len() == 22 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The Worker's half: what it tells artifact `aid`'s own server of a site
/// request whose visitor cookie is `cookie`, by `instance`, the instance's
/// visitor keys when it knows them. Nothing for no cookie or one without a
/// minted secret's form; [`Told::Earlier`] with the visitor ID the
/// instance's keys make for one they minted; [`Told::Unchecked`] for any
/// other of a minted secret's form when the keys are not known; nothing
/// when they are known and refuse it: one `aid`'s own keys minted, which
/// the server checks itself, or one no one minted. The instance's keys
/// make no artifact's ([`VisitorKeys::of_clax`]): the Worker can neither
/// mint nor check a cookie of any clax's own.
pub fn worker_told(
    instance: Option<&VisitorKeys>,
    aid: &ArtifactId,
    cookie: Option<&str>,
) -> Option<Told> {
    let secret = cookie.filter(|c| visitor_secret_form(c))?;
    let Some(keys) = instance else {
        return Some(Told::Unchecked);
    };
    visitor_secret_ok(keys, secret).then(|| Told::Earlier(visitor_id(keys, aid, secret)))
}

/// Who a visitor cookie the server's own keys refused stands for.
pub enum Earlier {
    /// A visitor the instance's keys minted it for: their visitor ID.
    Known(String),
    /// No one's: a new visitor.
    Unknown,
    /// Not known now (the Worker could not check it and no bridge row
    /// keeps it): the request's answer.
    Busy(ApiError),
}

/// Who visitor secret `secret`, which `s`'s own keys refused, stands for on
/// its site, by what the Worker told (`told`; see the module docs). On a server that is no clax's own (no `AppState::instance_link`)
/// no one: only the Worker tells, and only a clax's own server listens.
pub async fn earlier(s: &AppState, secret: &str, told: Option<&Told>) -> Earlier {
    let (Some(told), true) = (told, s.instance_link.is_some()) else {
        return Earlier::Unknown;
    };
    if !visitor_secret_form(secret) {
        return Earlier::Unknown;
    }
    let hash = clax_core::secret::sha256_hex(secret);
    let h = hash.clone();
    let kept = s.store_call(move |st| st.clax_visitor_of(&h)).await;
    match told {
        Told::Earlier(id) => {
            if !matches!(&kept, Ok(Some(k)) if k == id) {
                let (h, i) = (hash, id.clone());
                if let Err(e) = s.store_call(move |st| st.clax_visitor_keep(&h, &i)).await {
                    tracing::warn!(code = e.code, "an earlier visitor's ID was not kept");
                }
            }
            Earlier::Known(id.clone())
        }
        Told::Unchecked => match kept {
            Ok(Some(id)) => Earlier::Known(id),
            Ok(None) => Earlier::Busy(ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "instance_unreachable",
                "the instance did not answer; try again shortly",
            )),
            Err(e) => Earlier::Busy(e),
        },
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use crate::site_access::mint_visitor_secret;

    fn aid() -> ArtifactId {
        ArtifactId::parse("7q3k9mzx2b4t").unwrap()
    }

    /// An earlier cookie is told by the visitor ID the instance computes
    /// for it (its own keys, the token's MAC of the secret and the
    /// artifact's ID, as before each clax had keys of its own); a cookie
    /// the artifact's own keys minted is left to its server; anything else
    /// is told nothing (a new visitor) when the keys are known, and
    /// unchecked when they are not, unless it has no minted secret's form.
    #[test]
    fn the_worker_tells_an_earlier_cookie_s_id_and_nothing_of_any_other() {
        let token = "tok";
        let instance = VisitorKeys::of_token(token);
        let a = aid();
        let earlier = mint_visitor_secret(&instance);
        let id = format!(
            "v_{}",
            &crate::hosted::keyed_mac(
                token,
                "clax site visitor ID",
                &format!("{earlier} {}", a.as_str())
            )[..22]
        );
        assert_eq!(
            worker_told(Some(&instance), &a, Some(&earlier)),
            Some(Told::Earlier(id.clone()))
        );
        let own = mint_visitor_secret(&VisitorKeys::of_clax(token, &a));
        assert_eq!(worker_told(Some(&instance), &a, Some(&own)), None);
        let other = ArtifactId::parse("8q3k9mzx2b4t").unwrap();
        let elsewhere = mint_visitor_secret(&VisitorKeys::of_clax(token, &other));
        assert_eq!(worker_told(Some(&instance), &a, Some(&elsewhere)), None);
        let made_up = format!("{:0>22}.{:032x}", 7, 7);
        assert_eq!(worker_told(Some(&instance), &a, Some(&made_up)), None);
        for garbage in ["", "x", "someone-elses.id", "v_0123456789abcdef012345"] {
            assert_eq!(
                worker_told(Some(&instance), &a, Some(garbage)),
                None,
                "{garbage}"
            );
            assert_eq!(worker_told(None, &a, Some(garbage)), None, "{garbage}");
        }
        assert_eq!(worker_told(Some(&instance), &a, None), None);
        for c in [&earlier, &own, &made_up] {
            assert_eq!(worker_told(None, &a, Some(c)), Some(Told::Unchecked));
        }
        // As the header carries it, and nothing else parses.
        for t in [Told::Earlier(id), Told::Unchecked] {
            assert_eq!(Told::parse(t.header_value()), Some(t));
        }
        for v in ["", "v_", "v_0123456789ABCDEF012345", "1", "unchecked "] {
            assert_eq!(Told::parse(v), None, "{v}");
        }
    }
}
