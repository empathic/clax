//! What a site host's responses may load and run and who may frame them:
//! the `Content-Security-Policy` of every site response ([`site_policy`],
//! one function for the local daemon, a hosted one and the Worker), which
//! keeps an artifact's pages to their own site ([`lockdown`]), and the
//! service worker a site host answers for any registration
//! ([`SERVICE_WORKER_KILL_SWITCH`]). The site layer
//! ([`crate::host::site_layer`], through
//! [`crate::site_access::site_response_headers`], and the Worker's static
//! files through [`crate::site_access::site_headers`]) puts the lockdown on
//! every site response a content route did not give its own policy
//! ([`ContentPolicySet`]).
//!
//! An artifact whose administrator set its `Content-Security-Policy` to
//! `unrestricted` (`artifacts.content_security_policy`) keeps only the
//! framing on its own content (`clax_server::routes::content`), and its
//! service worker's script is its own file; every other response on its
//! site, and every response on a site left at `self`, is as above. Its
//! active `frame` declaration widens the framing of its live root
//! (`frame.share`) and the frames its content may show (`frame.sites`):
//! [`site_policy`].

use axum::http::{HeaderMap, header};

/// A service worker script for any registration or update on a site host
/// whose `Content-Security-Policy` setting is `self`: it installs, then
/// unregisters itself, and handles no fetch. A page's own worker script
/// never runs (a worker answers its frames with documents that carry no
/// policy), and a worker a page registered before, while its site was
/// `unrestricted` among others, is replaced and removed at its next update
/// check.
pub const SERVICE_WORKER_KILL_SWITCH: &str = "self.addEventListener(\"install\",()=>self.skipWaiting());\
self.addEventListener(\"activate\",e=>e.waitUntil(self.registration.unregister()));";

/// Whether `req` asks for a service worker's script (`Service-Worker:
/// script`).
pub fn wants_service_worker(req: &HeaderMap) -> bool {
    req.get("service-worker")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"script"))
}

/// The lockdown policy of a site response, after `frame` (its
/// `frame-ancestors`, [`site_policy`]): the page
/// loads its own site's files, the bridge and its parts, its assets
/// (`/_clax/blob/`), and `data:` and `blob:` URLs; it fetches (`fetch`,
/// XHR, WebSocket, EventSource, beacons, JSON modules) only its own site,
/// whose `/_clax/api/` is its runtime; no plugins, base URL or form posts.
/// Inline and evaluated scripts and inline styles run, being the page's
/// own. The network beyond its site is the `net` capability's, through the
/// shell. A page's own `<meta>` policy still applies in full beside it.
pub fn lockdown(frame: &str) -> String {
    format!(
        "{frame}; default-src 'self' data: blob:; \
         script-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; \
         style-src 'self' 'unsafe-inline' data: blob:; \
         connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'"
    )
}

/// The request's `Host` when it is a plain host and port (letters, digits,
/// `.`, `-`, `:`, `[`, `]`), else `fallback` (the daemon's own host): a
/// crafted `Host` never reaches a policy.
pub fn plain_host<'a>(req: &'a HeaderMap, fallback: &'a str) -> &'a str {
    let plain = |h: &str| {
        !h.is_empty()
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
    };
    req.get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .filter(|h| plain(h))
        .unwrap_or(fallback)
}

/// Where a site's pages are served and who frames them, for [`site_policy`]:
/// the shell's origins ([`crate::site_access::shell_origins`]), and the
/// scheme, site domain and port every artifact's site origin is on here
/// ([`crate::host::origin_of`]: `http`, `localhost` and the `Host`'s port
/// on a local daemon; `https` and the site domain on a hosted one; an
/// embedding app's content scheme and domain, with no port).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteFraming {
    pub shells: Vec<String>,
    pub scheme: String,
    pub domain: String,
    pub port: Option<u16>,
}

impl SiteFraming {
    /// Artifact `id`'s site origin.
    fn origin(&self, id: &clax_core::ArtifactId) -> String {
        crate::host::origin_of(&self.scheme, &self.domain, id, self.port)
    }
}

/// Which response of an artifact's site a policy is for ([`site_policy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyFor {
    /// Its live root: the artifact's own content of its current version at a
    /// path not under `/_clax/`. Framed also by whom its active
    /// `frame.share` names.
    LiveRoot,
    /// The 404 of a path not under `/_clax/` that its current version
    /// lacks: framed as the live root (so a framed page's link to a page it
    /// does not have shows the 404, not a refused frame), and the lockdown
    /// whatever the setting, as every response of Clax's own is.
    RootMissing,
    /// Its own content anywhere else that a browser revalidates: a version
    /// under `/_clax/v/<n>/`, a draft. Framed by the shell alone.
    Content,
    /// Its own content served immutable (a version's file that is not a
    /// page, under `/_clax/v/<n>/`): framed by the shell alone, and with no
    /// `frame-src` beyond the lockdown's, as a copy a browser keeps for a
    /// year would outlive a withdrawn approval.
    Immutable,
    /// A live page's snapshot: the framing alone (its route sends the
    /// snapshot's own policy beside it).
    Snapshot,
    /// Any other response of the site (`/_clax/…`, an error, a redirect, the
    /// UI's files): the lockdown after the shell's framing.
    Other,
}

/// The `Content-Security-Policy` of a site response: one pure function of
/// who frames the site (`site`), the artifact's active declaration
/// (`active`, of which only `frame` counts), its `Content-Security-Policy`
/// setting (`csp`) and which response it is (`kind`).
///
/// - `frame-ancestors 'self'` and the shell's origins, always; on the live
///   root ([`PolicyFor::LiveRoot`], and its 404s, [`PolicyFor::RootMissing`])
///   then the site origin of each artifact
///   its active `frame.share` names, or `*` for `"*"` (the shell's origins
///   stay: `*` matches no `clax://app`).
/// - A snapshot's policy is that framing alone, and so is the artifact's
///   own content's at `unrestricted` (no source restrictions); every other
///   response's is the lockdown after it ([`lockdown`]).
/// - The artifact's own content at `self`, but one served immutable, then
///   takes `frame-src 'self' data: blob:` and the site origin of each
///   approved `frame.sites` entry, when there is one. The lockdown's form
///   is kept (it starts with `frame-ancestors` and carries `connect-src
///   'self'; object-src 'none'; base-uri 'none'; form-action 'none'`), as
///   the bridge recognizes it by it (`web/bridge/src/blocked.ts`).
///
/// With no `frame` declared every policy is the one sent before `frame`
/// existed, byte for byte. Neither side's artifact is looked up: the
/// browser enforces both.
pub fn site_policy(
    site: &SiteFraming,
    active: &serde_json::Value,
    csp: clax_store::site_sessions::ContentSecurityPolicy,
    kind: PolicyFor,
) -> String {
    use clax_core::frame::frame_sites;
    use clax_store::site_sessions::ContentSecurityPolicy;
    let ancestors = frame_ancestors(site, active, kind);
    match kind {
        PolicyFor::Snapshot => ancestors,
        PolicyFor::Other | PolicyFor::RootMissing => lockdown(&ancestors),
        _ if csp == ContentSecurityPolicy::Unrestricted => ancestors,
        _ => {
            let mut p = lockdown(&ancestors);
            let sites = if kind == PolicyFor::Immutable {
                Vec::new()
            } else {
                frame_sites(active)
            };
            if !sites.is_empty() {
                p.push_str("; frame-src 'self' data: blob:");
                for id in &sites {
                    p.push(' ');
                    p.push_str(&site.origin(id));
                }
            }
            p
        }
    }
}

/// The `frame-ancestors` directive of [`site_policy`]: `'self'` and the
/// shell's origins, then on the live root ([`PolicyFor::LiveRoot`],
/// [`PolicyFor::RootMissing`]) the site origin of each artifact the active
/// `frame.share` names, or `*` for `"*"`. A page of Clax's own that stands
/// in for the live root in a frame (the framed sign-in page,
/// [`crate::site_access::framed_signin_page`]) carries it after its own
/// sources.
pub fn frame_ancestors(site: &SiteFraming, active: &serde_json::Value, kind: PolicyFor) -> String {
    use clax_core::frame::{FrameShare, frame_share};
    let mut ancestors = String::from("frame-ancestors 'self'");
    for o in &site.shells {
        ancestors.push(' ');
        ancestors.push_str(o);
    }
    if matches!(kind, PolicyFor::LiveRoot | PolicyFor::RootMissing) {
        match frame_share(active) {
            FrameShare::None => {}
            FrameShare::These(ids) => {
                for id in &ids {
                    ancestors.push(' ');
                    ancestors.push_str(&site.origin(id));
                }
            }
            FrameShare::Anyone => ancestors.push_str(" *"),
        }
    }
    ancestors
}

/// Response extension: the content route set this response's policy itself
/// (a live page's snapshot keeps only its framing part and the snapshot's
/// own policy); the site layer adds the lockdown to every other.
#[derive(Clone, Copy)]
pub struct ContentPolicySet;

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    use clax_store::site_sessions::ContentSecurityPolicy::{self, SelfOnly, Unrestricted};
    use serde_json::{Value, json};

    const A: &str = "7q3k9mzx2b4t";
    const B: &str = "8r4m0nay3c5v";

    /// The lockdown after its framing, as written before `frame` existed.
    const TAIL: &str = "; default-src 'self' data: blob:; \
        script-src 'self' 'unsafe-inline' 'unsafe-eval' data: blob:; \
        style-src 'self' 'unsafe-inline' data: blob:; \
        connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'";

    fn local() -> SiteFraming {
        SiteFraming {
            shells: vec![
                "http://localhost:7480".into(),
                "http://127.0.0.1:7480".into(),
            ],
            scheme: "http".into(),
            domain: "localhost".into(),
            port: Some(7480),
        }
    }

    fn hosted() -> SiteFraming {
        SiteFraming {
            shells: vec!["https://clax.example".into()],
            scheme: "https".into(),
            domain: "clax.run".into(),
            port: None,
        }
    }

    /// An app embedding the core: its shell beside the loopback names, its
    /// content origins `clax://<id>.c`.
    fn app() -> SiteFraming {
        SiteFraming {
            shells: vec![
                "http://localhost".into(),
                "http://127.0.0.1".into(),
                "clax://app".into(),
            ],
            scheme: "clax".into(),
            domain: "c".into(),
            port: None,
        }
    }

    const L: &str = "frame-ancestors 'self' http://localhost:7480 http://127.0.0.1:7480";
    const H: &str = "frame-ancestors 'self' https://clax.example";
    const P: &str = "frame-ancestors 'self' http://localhost http://127.0.0.1 clax://app";

    #[test]
    fn the_policy_of_each_response_reads_as_its_specification() {
        let nothing = json!({});
        let share_b = json!({"frame": {"share": [B]}});
        let share_any = json!({"frame": {"share": "*"}});
        let sites_b = json!({"frame": {"sites": [B]}});
        let both = json!({"frame": {"sites": [A, B], "share": [B, A]}});
        let lb = format!("http://{B}.localhost:7480");
        let la = format!("http://{A}.localhost:7480");
        let hb = format!("https://{B}.clax.run");
        let ha = format!("https://{A}.clax.run");
        let pb = format!("clax://{B}.c");
        let cases: Vec<(
            &str,
            SiteFraming,
            &Value,
            ContentSecurityPolicy,
            PolicyFor,
            String,
        )> = vec![
            // Who may frame the live root: the shell, then the share.
            (
                "no share",
                local(),
                &nothing,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{L}{TAIL}"),
            ),
            (
                "a named share, local",
                local(),
                &share_b,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{L} {lb}{TAIL}"),
            ),
            (
                "a named share, hosted",
                hosted(),
                &share_b,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{H} {hb}{TAIL}"),
            ),
            (
                "a named share, in the app",
                app(),
                &share_b,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{P} {pb}{TAIL}"),
            ),
            (
                "any site keeps the shells",
                local(),
                &share_any,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{L} *{TAIL}"),
            ),
            (
                "any site, in the app",
                app(),
                &share_any,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{P} *{TAIL}"),
            ),
            (
                "a share at unrestricted",
                hosted(),
                &share_any,
                Unrestricted,
                PolicyFor::LiveRoot,
                format!("{H} *"),
            ),
            // Everything but the live root is the shell's alone.
            (
                "a pinned version or a draft",
                local(),
                &share_any,
                SelfOnly,
                PolicyFor::Content,
                format!("{L}{TAIL}"),
            ),
            (
                "an immutable file",
                hosted(),
                &share_b,
                SelfOnly,
                PolicyFor::Immutable,
                format!("{H}{TAIL}"),
            ),
            (
                "a snapshot",
                local(),
                &share_any,
                SelfOnly,
                PolicyFor::Snapshot,
                L.to_string(),
            ),
            // A path the live root lacks: framed as the live root, the
            // lockdown whatever the setting, and nothing framed from it.
            (
                "a 404 at the root",
                local(),
                &both,
                SelfOnly,
                PolicyFor::RootMissing,
                format!("{L} {lb} {la}{TAIL}"),
            ),
            (
                "a 404 at the root at unrestricted",
                hosted(),
                &share_any,
                Unrestricted,
                PolicyFor::RootMissing,
                format!("{H} *{TAIL}"),
            ),
            (
                "anything else",
                hosted(),
                &share_any,
                SelfOnly,
                PolicyFor::Other,
                format!("{H}{TAIL}"),
            ),
            // What the artifact frames: its approved sites, at self.
            (
                "approved sites on the live root",
                local(),
                &sites_b,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{L}{TAIL}; frame-src 'self' data: blob: {lb}"),
            ),
            (
                "approved sites on a pinned version",
                hosted(),
                &sites_b,
                SelfOnly,
                PolicyFor::Content,
                format!("{H}{TAIL}; frame-src 'self' data: blob: {hb}"),
            ),
            (
                "approved sites in the app",
                app(),
                &sites_b,
                SelfOnly,
                PolicyFor::Content,
                format!("{P}{TAIL}; frame-src 'self' data: blob: {pb}"),
            ),
            (
                "no frame-src on what a browser keeps",
                local(),
                &sites_b,
                SelfOnly,
                PolicyFor::Immutable,
                format!("{L}{TAIL}"),
            ),
            (
                "no frame-src beyond the content",
                local(),
                &sites_b,
                SelfOnly,
                PolicyFor::Other,
                format!("{L}{TAIL}"),
            ),
            (
                "no restrictions at unrestricted",
                local(),
                &sites_b,
                Unrestricted,
                PolicyFor::LiveRoot,
                L.to_string(),
            ),
            (
                "both, in declared order",
                hosted(),
                &both,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{H} {hb} {ha}{TAIL}; frame-src 'self' data: blob: {ha} {hb}"),
            ),
            (
                "both, local",
                local(),
                &both,
                SelfOnly,
                PolicyFor::LiveRoot,
                format!("{L} {lb} {la}{TAIL}; frame-src 'self' data: blob: {la} {lb}"),
            ),
        ];
        for (name, site, active, csp, kind, want) in cases {
            assert_eq!(site_policy(&site, active, csp, kind), want, "{name}");
        }
    }

    #[test]
    fn with_no_frame_declared_every_policy_is_the_one_sent_before_frame() {
        // As main computed them: the framing alone for a snapshot and for
        // the artifact's own content at unrestricted, else the lockdown after
        // it.
        let before = |shells: &[String], csp: ContentSecurityPolicy, kind: PolicyFor| {
            let frame = format!("frame-ancestors 'self' {}", shells.join(" "));
            match (kind, csp) {
                (PolicyFor::Snapshot, _) => frame,
                // A 404 at the root was the site layer's, as any other.
                (PolicyFor::Other | PolicyFor::RootMissing, _) | (_, SelfOnly) => {
                    format!("{frame}{TAIL}")
                }
                (_, Unrestricted) => frame,
            }
        };
        let without = [
            json!({}),
            json!(null),
            json!({"frame": {}}),
            json!({"frame": {"share": [], "sites": []}}),
            json!({"net": {"hosts": ["api.example.com"]}, "db": {}}),
            // Malformed: nothing of it counts.
            json!({"frame": {"sites": "*"}}),
        ];
        for site in [local(), hosted(), app()] {
            for active in &without {
                for csp in [SelfOnly, Unrestricted] {
                    for kind in [
                        PolicyFor::LiveRoot,
                        PolicyFor::RootMissing,
                        PolicyFor::Content,
                        PolicyFor::Immutable,
                        PolicyFor::Snapshot,
                        PolicyFor::Other,
                    ] {
                        assert_eq!(
                            site_policy(&site, active, csp, kind),
                            before(&site.shells, csp, kind),
                            "{active} {csp:?} {kind:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_policy_with_frame_src_is_still_taken_for_the_lockdown() {
        // The bridge's test (web/bridge/src/blocked.ts, isLockdown): it
        // starts with frame-ancestors and carries the lockdown's tail.
        let p = site_policy(
            &local(),
            &json!({"frame": {"sites": [B], "share": "*"}}),
            SelfOnly,
            PolicyFor::LiveRoot,
        );
        assert!(p.starts_with("frame-ancestors "), "{p}");
        assert!(
            p.contains(
                "connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'"
            ),
            "{p}"
        );
    }

    #[test]
    fn the_lockdown_keeps_a_page_to_its_own_site() {
        let p = lockdown("frame-ancestors 'self' clax://app");
        assert!(p.starts_with("frame-ancestors 'self' clax://app; "), "{p}");
        assert!(p.contains("connect-src 'self';"), "{p}");
        assert!(p.contains("form-action 'none'"), "{p}");
        assert!(!p.contains('*'), "{p}");
    }
}
