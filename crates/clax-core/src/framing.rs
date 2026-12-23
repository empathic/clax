//! Where the claxen of one Clax are served ([`SiteFraming`], [`origin_of`]),
//! and what a version's pages say of framing another clax that cannot
//! render as they and the version's declaration stand ([`Framing::findings`],
//! [`not_shared`]): advice for whoever publishes, never a refusal. What a
//! declaration may say is [`crate::frame`]'s; the headers a browser enforces
//! are `clax_http::content_policy`'s.

use crate::ArtifactId;
use crate::frame::{FrameShare, MAX_FRAME_IDS, frame_share, frame_sites};
use serde_json::{Value, json};

/// Where a site's pages are served and who frames them: the shell's origins
/// (`clax_http::site_access::shell_origins`), and the scheme, site domain
/// and port every artifact's site origin is on here ([`origin_of`]: `http`,
/// `localhost` and the daemon's port on a local daemon; `https` and the site
/// domain on a hosted one; an embedding app's content scheme and domain,
/// with no port).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteFraming {
    pub shells: Vec<String>,
    pub scheme: String,
    pub domain: String,
    pub port: Option<u16>,
}

impl SiteFraming {
    /// Artifact `id`'s site origin.
    #[must_use]
    pub fn origin(&self, id: &ArtifactId) -> String {
        origin_of(&self.scheme, &self.domain, id, self.port)
    }
}

/// `id`'s site origin under site domain `domain` on `scheme`, naming `port`
/// unless it is the scheme's default (80 for `http`, 443 for `https`).
#[must_use]
pub fn origin_of(scheme: &str, domain: &str, id: &ArtifactId, port: Option<u16>) -> String {
    let default = match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    match port.filter(|p| Some(*p) != default) {
        Some(p) => format!("{scheme}://{id}.{domain}:{p}"),
        None => format!("{scheme}://{id}.{domain}"),
    }
}

/// The version whose pages [`Framing::findings`] reads.
#[derive(Clone, Copy, Debug)]
pub struct Framing<'a> {
    /// Its artifact's ID, `None` before it has one.
    pub own: Option<&'a ArtifactId>,
    pub site: &'a SiteFraming,
    /// The declaration the version declares.
    pub declared: &'a Value,
    /// Its artifact is served without Clax's source restrictions
    /// (`content_security_policy: "unrestricted"`), so it needs no
    /// `frame.sites`.
    pub unrestricted: bool,
}

/// Another clax a page names in a way it cannot frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameFinding {
    /// The page that names it.
    pub path: String,
    /// The clax named.
    pub id: ArtifactId,
    /// What is wrong if the page frames it, the address to frame, and what
    /// each of the two declares.
    pub message: String,
}

/// Whether `html` holds an element that frames another document.
#[must_use]
pub fn has_frame(html: &str) -> bool {
    let bytes = html.as_bytes();
    bytes.iter().enumerate().any(|(i, b)| {
        *b == b'<'
            && ["iframe", "frame", "embed", "object"].iter().any(|name| {
                let end = i + 1 + name.len();
                bytes
                    .get(i + 1..end)
                    .is_some_and(|t| t.eq_ignore_ascii_case(name.as_bytes()))
                    && bytes
                        .get(end)
                        .is_some_and(|c| c.is_ascii_whitespace() || b"/>".contains(c))
            })
    })
}

/// How a page names one other clax.
struct Named {
    path: String,
    id: ArtifactId,
    /// The shell address it names it by, when it does.
    shell: Option<String>,
    /// It names the clax's site origin.
    site: bool,
}

/// The artifact ID `text` starts with.
fn leading_id(text: &str) -> Option<ArtifactId> {
    ArtifactId::parse(text.get(..crate::ids::ARTIFACT_ID_LEN)?).ok()
}

/// Whether `after`, the text after an ID in a path, goes on with the ID's
/// segment.
fn in_segment(after: &str) -> bool {
    after
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// Whether `after`, the text after an origin, goes on with its host or port.
fn in_origin(after: &str) -> bool {
    let mut next = after.bytes();
    match next.next() {
        Some(b'.') => next.next().is_some_and(|b| b.is_ascii_alphanumeric()),
        Some(b) => b.is_ascii_alphanumeric() || b"-:".contains(&b),
        None => false,
    }
}

/// `{"frame": {<key>: [<id>]}}`, as the `capabilities` of a `clax.json`.
fn declares(key: &str, id: &str) -> String {
    json!({"frame": {key: [id]}}).to_string()
}

impl Framing<'_> {
    /// Every other clax `text` names by its shell address (its offset, its
    /// ID, that address) or its site origin (no address), in order.
    fn mentions(&self, text: &str) -> Vec<(usize, ArtifactId, Option<String>)> {
        let mut out = Vec::new();
        for shell in &self.site.shells {
            let prefix = format!("{shell}/a/");
            for (at, _) in text.match_indices(&prefix) {
                let rest = &text[at + prefix.len()..];
                if let Some(id) = leading_id(rest)
                    && !in_segment(&rest[id.as_str().len()..])
                {
                    let address = format!("{prefix}{id}");
                    out.push((at, id, Some(address)));
                }
            }
        }
        let scheme = format!("{}://", self.site.scheme);
        for (at, _) in text.match_indices(&scheme) {
            let rest = &text[at..];
            if let Some(id) = leading_id(&rest[scheme.len()..])
                && let Some(after) = rest.strip_prefix(&self.site.origin(&id))
                && !in_origin(after)
            {
                out.push((at, id, None));
            }
        }
        out.sort_by_key(|(at, ..)| *at);
        out
    }

    /// The other claxen the version's `pages` (each a path and its HTML)
    /// name in a way they cannot be framed, of the pages that hold a frame
    /// ([`has_frame`]): by the shell address, `<shell>/a/<ID>`, which is for
    /// a link and refused in a frame; or by a site origin the version does
    /// not declare in `frame.sites`. The text, markup and inline scripts
    /// alike, does not say whether an address is linked or framed, so each
    /// message is conditional.
    ///
    /// One finding per clax, in the order the pages first name them, at most
    /// [`MAX_FRAME_IDS`]. None for the artifact itself, nor for a clax the
    /// version declares (or needs not to) and names by its site origin: its
    /// shell address beside that is taken for a link.
    #[must_use]
    pub fn findings<'p>(
        &self,
        pages: impl IntoIterator<Item = (&'p str, &'p str)>,
    ) -> Vec<FrameFinding> {
        let mut named: Vec<Named> = Vec::new();
        for (path, text) in pages {
            if !has_frame(text) {
                continue;
            }
            for (_, id, shell) in self.mentions(text) {
                if Some(&id) == self.own {
                    continue;
                }
                let site = shell.is_none();
                match named.iter_mut().find(|n| n.id == id) {
                    Some(n) => {
                        n.site |= site;
                        if n.shell.is_none() && shell.is_some() {
                            n.path = path.to_string();
                            n.shell = shell;
                        }
                    }
                    None => named.push(Named {
                        path: path.to_string(),
                        id,
                        shell,
                        site,
                    }),
                }
            }
        }
        let sites = frame_sites(self.declared);
        named
            .into_iter()
            .filter_map(|n| {
                let declared = sites.contains(&n.id);
                if n.site && (declared || self.unrestricted) {
                    return None;
                }
                Some(FrameFinding {
                    message: self.message(&n, declared),
                    path: n.path,
                    id: n.id,
                })
            })
            .take(MAX_FRAME_IDS)
            .collect()
    }

    fn message(&self, n: &Named, declared: bool) -> String {
        let id = &n.id;
        let root = format!("{}/", self.site.origin(id));
        let wrong = match &n.shell {
            Some(address) => format!(
                "this page names clax {id} by its shell address, {address}, which is for a link and is blocked in a frame"
            ),
            None => format!(
                "this page names the site of clax {id}, which this version does not declare in frame.sites, so a frame of it is blocked"
            ),
        };
        let declare = if declared {
            format!(
                "; keep {} declared in clax.json",
                declares("sites", id.as_str())
            )
        } else if self.unrestricted {
            String::new()
        } else {
            format!(
                "; declare {} in this clax's clax.json, which its person then approves in Clax",
                declares("sites", id.as_str())
            )
        };
        format!(
            "{wrong}. If this page frames it: frame its site root, {root}{declare}; and clax {id} must declare {} (or \"*\")",
            self.share()
        )
    }

    /// The `frame.share` declaration that lets this clax show another.
    fn share(&self) -> String {
        declares("share", self.own.map_or("<this clax's ID>", |o| o.as_str()))
    }
}

/// What to tell the publisher of clax `own`, which declares `other` in
/// `frame.sites`, when `other`'s active declaration, `active`, does not let
/// `own` frame it; `None` when it does.
#[must_use]
pub fn not_shared(own: &ArtifactId, other: &ArtifactId, active: &Value) -> Option<String> {
    let shared = match frame_share(active) {
        FrameShare::Anyone => true,
        FrameShare::These(ids) => ids.contains(own),
        FrameShare::None => false,
    };
    (!shared).then(|| {
        format!(
            "clax {other} does not yet let this clax show it, so a frame of it is blocked: clax {other} must declare {} (or \"*\")",
            declares("share", own.as_str())
        )
    })
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const A: &str = "7q3k9mzx2b4t";
    const B: &str = "8r4m0nay3c5v";
    const C: &str = "9s5n1pbz4d6w";

    fn id(s: &str) -> ArtifactId {
        ArtifactId::parse(s).unwrap()
    }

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

    fn app() -> SiteFraming {
        SiteFraming {
            shells: vec!["http://localhost".into(), "clax://app".into()],
            scheme: "clax".into(),
            domain: "c".into(),
            port: None,
        }
    }

    /// The findings of `pages`, as `path:ID` and whether each says the shell
    /// address is the trouble.
    fn found(f: Framing<'_>, pages: &[(&str, &str)]) -> Vec<(String, bool)> {
        f.findings(pages.iter().copied())
            .into_iter()
            .map(|f| {
                (
                    format!("{}:{}", f.path, f.id),
                    f.message.contains("by its shell address"),
                )
            })
            .collect()
    }

    /// What it shows, the instance, the declaration, the page, and each
    /// finding's clax with whether it is by the shell address.
    type Case<'a> = (&'a str, SiteFraming, &'a Value, String, Vec<(String, bool)>);

    #[test]
    fn a_page_is_told_of_each_clax_it_cannot_frame() {
        let none = json!({});
        let sites_b = json!({"frame": {"sites": [B]}});
        let shell = |b: &str| (format!("index.html:{b}"), true);
        let site = |b: &str| (format!("index.html:{b}"), false);
        let cases: Vec<Case> = vec![
            (
                "the shell address in a script's string",
                hosted(),
                &none,
                format!(
                    "<iframe id=f></iframe><script>const g = {{url: \"https://clax.example/a/{B}\"}}; f.src = g.url;</script>"
                ),
                vec![shell(B)],
            ),
            (
                "the shell address in markup, on the other loopback name",
                local(),
                &none,
                format!("<IFRAME src='http://127.0.0.1:7480/a/{B}?v=2'></IFRAME>"),
                vec![shell(B)],
            ),
            (
                "the shell address of a declared clax",
                hosted(),
                &sites_b,
                format!("<iframe src=https://clax.example/a/{B}></iframe>"),
                vec![shell(B)],
            ),
            (
                "an undeclared site",
                local(),
                &none,
                format!("<iframe src=\"http://{B}.localhost:7480/\"></iframe>"),
                vec![site(B)],
            ),
            (
                "an undeclared site, in the app",
                app(),
                &none,
                format!("<object data=\"clax://{B}.c\"></object>"),
                vec![site(B)],
            ),
            (
                "a declared site",
                hosted(),
                &sites_b,
                format!("<iframe src=\"https://{B}.clax.run/\"></iframe>"),
                vec![],
            ),
            (
                "a declared site, and a link to open it in Clax",
                hosted(),
                &sites_b,
                format!(
                    "<a href=\"https://clax.example/a/{B}\">Open</a><iframe src=\"https://{B}.clax.run/\"></iframe>"
                ),
                vec![],
            ),
            (
                "an undeclared site and its shell address are one finding",
                hosted(),
                &none,
                format!(
                    "<iframe src=\"https://{B}.clax.run/\"></iframe><a href=\"https://clax.example/a/{B}\">Open</a>"
                ),
                vec![shell(B)],
            ),
            (
                "each clax once, in the order named",
                hosted(),
                &none,
                format!(
                    "<embed src=\"https://{C}.clax.run\"><iframe src=\"https://clax.example/a/{B}\"></iframe> https://{C}.clax.run/x"
                ),
                vec![site(C), shell(B)],
            ),
            (
                "no frame",
                hosted(),
                &none,
                format!("<iframes><a href=\"https://clax.example/a/{B}\">Open</a>"),
                vec![],
            ),
            (
                "the page's own addresses",
                hosted(),
                &none,
                format!(
                    "<iframe src=\"https://{A}.clax.run/x\"></iframe> https://clax.example/a/{A}"
                ),
                vec![],
            ),
            (
                "addresses of nothing here",
                hosted(),
                &none,
                format!(
                    "<iframe src=\"https://clax.example/a/{B}x\"></iframe> https://clax.example/a/é{B} https://{B}.clax.run.example/ https://{B}.clax.run:81/ https://other.example/a/{B} http://{B}.localhost:7480/"
                ),
                vec![],
            ),
        ];
        for (name, on, declared, html, want) in cases {
            let own = id(A);
            let f = Framing {
                own: Some(&own),
                site: &on,
                declared,
                unrestricted: false,
            };
            assert_eq!(found(f, &[("index.html", &html)]), want, "{name}");
        }
    }

    #[test]
    fn a_finding_says_what_to_frame_and_what_each_side_declares() {
        let (own, on, none) = (id(A), local(), json!({}));
        let f = Framing {
            own: Some(&own),
            site: &on,
            declared: &none,
            unrestricted: false,
        };
        let shell = format!("<iframe src=\"http://localhost:7480/a/{B}\"></iframe>");
        let site = format!("<iframe src=\"http://{B}.localhost:7480/\"></iframe>");
        let ends = format!(
            "If this page frames it: frame its site root, http://{B}.localhost:7480/; declare {{\"frame\":{{\"sites\":[\"{B}\"]}}}} in this clax's clax.json, which its person then approves in Clax; and clax {B} must declare {{\"frame\":{{\"share\":[\"{A}\"]}}}} (or \"*\")"
        );
        let said = |f: Framing<'_>, html: &str| f.findings([("a.html", html)])[0].message.clone();
        assert_eq!(
            said(f, &shell),
            format!(
                "this page names clax {B} by its shell address, http://localhost:7480/a/{B}, which is for a link and is blocked in a frame. {ends}"
            )
        );
        assert_eq!(
            said(f, &site),
            format!(
                "this page names the site of clax {B}, which this version does not declare in frame.sites, so a frame of it is blocked. {ends}"
            )
        );
        // What is declared already is kept; what needs no declaration says
        // none; a clax with no ID yet says so.
        let sites = json!({"frame": {"sites": [B]}});
        let kept = said(
            Framing {
                declared: &sites,
                ..f
            },
            &shell,
        );
        assert!(kept.contains("; keep {\"frame\":"), "{kept}");
        let open = Framing {
            unrestricted: true,
            own: None,
            ..f
        };
        assert!(open.findings([("a.html", site.as_str())]).is_empty());
        let said = said(open, &shell);
        assert!(!said.contains("\"sites\""), "{said}");
        assert!(said.contains("[\"<this clax's ID>\"]"), "{said}");
    }

    #[test]
    fn findings_are_bounded_and_name_the_page_at_fault() {
        let (own, on, none) = (id(A), hosted(), json!({}));
        let f = Framing {
            own: Some(&own),
            site: &on,
            declared: &none,
            unrestricted: false,
        };
        let many: String = (0..MAX_FRAME_IDS + 4)
            .map(|n| format!("<iframe src=\"https://clax.example/a/8r4m0nay3c{n:02}\"></iframe>"))
            .collect();
        assert_eq!(f.findings([("a.html", many.as_str())]).len(), MAX_FRAME_IDS);
        let site = format!("<iframe src=\"https://{B}.clax.run/\"></iframe>");
        let shell = format!("<iframe src=\"https://clax.example/a/{B}\"></iframe>");
        assert_eq!(
            found(f, &[("a.html", &site), ("b.html", &shell)]),
            [(format!("b.html:{B}"), true)]
        );
    }

    #[test]
    fn a_clax_that_does_not_share_is_named_with_what_it_declares() {
        let (a, b) = (id(A), id(B));
        for (active, shares) in [
            (json!({}), false),
            (json!({"frame": {"sites": [A]}}), false),
            (json!({"frame": {"share": [C]}}), false),
            (json!({"frame": {"share": [C, A]}}), true),
            (json!({"frame": {"share": "*"}}), true),
        ] {
            assert_eq!(not_shared(&a, &b, &active).is_none(), shares, "{active}");
        }
        assert_eq!(
            not_shared(&a, &b, &json!({})).unwrap(),
            format!(
                "clax {B} does not yet let this clax show it, so a frame of it is blocked: clax {B} must declare {{\"frame\":{{\"share\":[\"{A}\"]}}}} (or \"*\")"
            )
        );
    }
}
