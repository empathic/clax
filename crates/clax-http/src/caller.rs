//! Which page started a request, as the browser reports it, for the
//! routes where a cookie alone is the credential.
//!
//! A browser sends, with every request, how the page that started it
//! relates to the origin it goes to (`Sec-Fetch-Site`, a header no page's
//! script can set), and names that page's origin on the requests that
//! could change something (`Origin`). [`Initiator`] is the first as a
//! type, so no rule compares the header's text itself.
//!
//! Who reads it: the viewer routes and the stream socket
//! ([`from_shells_origin`]), the `clax connect` link, a site's API, the
//! extension's check, and the first-load data a page embeds. Each trusts a
//! cookie (or nothing) with no second secret beside it, so where the
//! request came from is what keeps another site's page from using it.
//!
//! Who does not: an owner browser session
//! ([`crate::local_trust::session_counts`]). It needs its proof, which
//! only the daemon's own pages hold, so `Sec-Fetch-Site` is no part of
//! its rule.

use axum::http::{HeaderMap, header};

/// The page that started a request, as the browser says in
/// `Sec-Fetch-Site`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Initiator {
    /// No `Sec-Fetch-Site`: not a browser (a script, curl), or one too old
    /// to send it.
    Unmarked,
    /// `none`: the person, from outside any page (a typed address, a
    /// bookmark, `clax open`).
    Direct,
    /// `same-origin`: a page of the origin the request goes to.
    SameOrigin,
    /// A page of another origin: `same-site` (an artifact's
    /// `<id>.localhost` page, another port of the host) or `cross-site`.
    /// Also a value that is neither of the four, unreadable, or sent more
    /// than once, which no browser sends: it is trusted for nothing.
    Elsewhere,
}

impl Initiator {
    /// The initiator `headers` name.
    pub fn of(headers: &HeaderMap) -> Initiator {
        let mut all = headers.get_all("sec-fetch-site").iter();
        match (all.next().map(|v| v.to_str()), all.next()) {
            (None, _) => Initiator::Unmarked,
            (Some(Ok("none")), None) => Initiator::Direct,
            (Some(Ok("same-origin")), None) => Initiator::SameOrigin,
            _ => Initiator::Elsewhere,
        }
    }

    /// Whether a page of another origin started the request.
    pub fn elsewhere(self) -> bool {
        self == Initiator::Elsewhere
    }
}

/// Whether a request comes from the shell's own origin, as far as the
/// browser says: its `Origin` is `http://` or `https://` (a Worker served
/// over TLS) plus the request's `Host`, when that host is not an
/// artifact's; or it names no `Origin` (a script, curl) and no page of
/// another origin started it ([`Initiator::elsewhere`]: a page's `<img>`
/// or other no-cors `GET`, which a browser sends without `Origin`). An
/// artifact's origin (`<id>.localhost:<port>`), `null` and every foreign
/// origin are not it.
pub fn from_shells_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return !Initiator::of(headers).elsewhere();
    };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match (origin.to_str().ok(), host) {
        (Some(o), Some(h)) if !h.is_empty() && crate::host::artifact_host(h).is_none() => o
            .strip_prefix("http://")
            .or_else(|| o.strip_prefix("https://"))
            .is_some_and(|rest| rest.eq_ignore_ascii_case(h)),
        _ => false,
    }
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use axum::http::{HeaderName, HeaderValue};

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn an_initiator_is_what_the_browser_says_and_elsewhere_when_it_says_anything_else() {
        let of = |pairs: &[(&str, &str)]| Initiator::of(&headers(pairs));
        assert_eq!(of(&[]), Initiator::Unmarked);
        assert_eq!(of(&[("sec-fetch-site", "none")]), Initiator::Direct);
        assert_eq!(
            of(&[("sec-fetch-site", "same-origin")]),
            Initiator::SameOrigin
        );
        for other in ["same-site", "cross-site", "", "None", "same-origin, none"] {
            assert_eq!(
                of(&[("sec-fetch-site", other)]),
                Initiator::Elsewhere,
                "{other:?}"
            );
        }
        assert_eq!(
            of(&[("sec-fetch-site", "none"), ("sec-fetch-site", "none")]),
            Initiator::Elsewhere
        );
        let mut unreadable = HeaderMap::new();
        unreadable.insert("sec-fetch-site", HeaderValue::from_bytes(b"\xff").unwrap());
        assert_eq!(Initiator::of(&unreadable), Initiator::Elsewhere);
    }

    #[test]
    fn the_shells_origin_is_the_requests_own_host_and_never_an_artifacts() {
        let host = ("host", "localhost:7480");
        assert!(from_shells_origin(&headers(&[host])));
        assert!(from_shells_origin(&headers(&[
            host,
            ("sec-fetch-site", "same-origin")
        ])));
        for site in ["same-site", "cross-site"] {
            assert!(
                !from_shells_origin(&headers(&[host, ("sec-fetch-site", site)])),
                "{site}"
            );
        }
        for own in ["http://localhost:7480", "https://LOCALHOST:7480"] {
            assert!(
                from_shells_origin(&headers(&[host, ("origin", own)])),
                "{own}"
            );
        }
        for foreign in [
            "http://localhost:7481",
            "http://abc.localhost:7480",
            "null",
            "https://evil.example",
        ] {
            assert!(
                !from_shells_origin(&headers(&[host, ("origin", foreign)])),
                "{foreign}"
            );
        }
        // An artifact's own host is no shell, whatever origin it names.
        assert!(!from_shells_origin(&headers(&[
            ("host", "7q3k9mzx2b4t.localhost:7480"),
            ("origin", "http://7q3k9mzx2b4t.localhost:7480"),
        ])));
        assert!(!from_shells_origin(&headers(&[(
            "origin",
            "http://localhost:7480"
        )])));
    }
}
