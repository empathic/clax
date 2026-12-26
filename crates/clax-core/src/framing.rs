//! Where the claxen of one Clax are served ([`SiteFraming`], [`origin_of`]),
//! and what a version's pages say of framing another clax that cannot
//! render as they and the version's declaration stand ([`Framing::findings`],
//! [`not_shared`]): advice for whoever publishes, never a refusal. What a
//! declaration may say is [`crate::frame`]'s; the headers a browser enforces
//! are `clax_http::content_policy`'s.

use crate::ArtifactId;
use crate::frame::{FrameShare, MAX_FRAME_IDS, frame_share, frame_sites};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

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
    /// What is wrong, the address to frame, and what each of the two
    /// declares.
    pub message: String,
}

/// What [`Framing::findings`] reads in a version's pages: each clax in one
/// list alone, each list in the order the pages first name them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameFindings {
    /// Frames that are blocked as the markup stands: an `<iframe>` or
    /// `<frame>` whose `src` is a shell address, or the site of a clax the
    /// version does not declare.
    pub certain: Vec<FrameFinding>,
    /// Addresses that are blocked if the page frames them. Its text does
    /// not say whether it frames them or links to them.
    pub conditional: Vec<FrameFinding>,
    /// Quoted strings that have the form of an artifact ID the version does
    /// not declare, which a page may make a site's address of. Whether one
    /// is a clax, and one the publisher may read, is the caller's to look
    /// up, and to say nothing of when it is not.
    pub candidates: Vec<FrameFinding>,
}

/// Most distinct claxen [`Framing::findings`] keeps track of: once a
/// version's pages have named this many, a further one is passed over.
pub const MAX_NAMED: usize = 256;

/// Most findings a publisher is told of.
pub const MAX_FINDINGS: usize = MAX_FRAME_IDS;

/// Whether `html` holds an `<iframe>` or a `<frame>`, in its markup or in a
/// script's text. `<object>` and `<embed>` do not count: a site's policy
/// blocks both (`object-src 'none'`), whatever its version declares.
#[must_use]
pub fn has_frame(html: &str) -> bool {
    html.match_indices('<')
        .any(|(at, _)| ["iframe", "frame"].iter().any(|n| opens(html, at, n)))
}

/// Whether a `name` tag opens at `at`, a `<` of `html`.
fn opens(html: &str, at: usize, name: &str) -> bool {
    let end = at + 1 + name.len();
    let bytes = html.as_bytes();
    bytes
        .get(at + 1..end)
        .is_some_and(|t| t.eq_ignore_ascii_case(name.as_bytes()))
        && bytes
            .get(end)
            .is_some_and(|c| c.is_ascii_whitespace() || b"/>".contains(c))
}

/// Elements whose content is text, never markup.
const TEXT_ELEMENTS: [&str; 5] = ["script", "style", "textarea", "title", "noscript"];

/// The `src` of each `<iframe>` and `<frame>` of `html`'s markup, with the
/// offset of its tag: not one in a comment, in an element whose content is
/// text, or beside a `srcdoc`, which a browser shows instead.
fn frame_srcs(html: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = html[from..].find('<').map(|i| from + i) {
        if html[at..].starts_with("<!--") {
            match html[at + 4..].find("-->") {
                Some(i) => from = at + 4 + i + 3,
                None => break,
            }
            continue;
        }
        if !html
            .as_bytes()
            .get(at + 1)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            from = at + 1;
            continue;
        }
        let (attrs, end) = attributes(html, at + 1);
        from = end;
        if let Some(name) = TEXT_ELEMENTS.iter().find(|n| opens(html, at, n)) {
            match html[from..]
                .match_indices("</")
                .find(|(i, _)| opens(html, from + i + 1, name))
            {
                Some((i, _)) => from += i + 2,
                None => break,
            }
        } else if opens(html, at, "iframe") || opens(html, at, "frame") {
            let of = |name: &str| attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
            if let (Some((_, src)), None) = (of("src"), of("srcdoc")) {
                out.push((at, src.trim()));
            }
        }
    }
    out
}

/// The attributes, each a name and its value as written, of the tag whose
/// name starts at `at`, and the offset after the tag.
fn attributes(html: &str, at: usize) -> (Vec<(&str, &str)>, usize) {
    let b = html.as_bytes();
    let past = |mut i: usize, on: &dyn Fn(u8) -> bool| {
        while i < b.len() && on(b[i]) {
            i += 1;
        }
        i
    };
    let space = |c: u8| c.is_ascii_whitespace();
    let mut out = Vec::new();
    let mut i = past(at, &|c| !space(c) && !b"/>".contains(&c));
    loop {
        i = past(i, &|c| space(c) || c == b'/');
        if i >= b.len() {
            return (out, i);
        }
        if b[i] == b'>' {
            return (out, i + 1);
        }
        // A name's first byte is one even when it is `=`.
        let end = past(i + 1, &|c| !space(c) && !b"/>=".contains(&c));
        let name = html.get(i..end).unwrap_or_default();
        i = end;
        let eq = past(i, &space);
        let mut value = "";
        if b.get(eq) == Some(&b'=') {
            let v = past(eq + 1, &space);
            (value, i) = match b.get(v) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = past(v + 1, &|c| c != q);
                    (&html[v + 1..end], (end + 1).min(b.len()))
                }
                _ => {
                    let end = past(v, &|c| !space(c) && c != b'>');
                    (&html[v..end], end)
                }
            };
        }
        out.push((name, value));
    }
}

/// How a page names another clax, the one it is told of first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    /// A frame's `src` is its shell address.
    FramesShell,
    /// A frame's `src` is on its site.
    FramesSite,
    /// Its shell address is in the text.
    Shell,
    /// Its site origin is in the text.
    Site,
    /// Its ID is a quoted string.
    Id,
}

/// One other clax the pages name.
struct Named {
    /// Where they first do: the page's index and the offset in it.
    first: (usize, usize),
    /// Each way they do: the first page's index, and the shell address
    /// (empty for the others).
    ways: BTreeMap<Way, (usize, String)>,
}

/// The other claxen the pages name, at most [`MAX_NAMED`].
struct Names<'a> {
    own: Option<&'a ArtifactId>,
    by_id: HashMap<ArtifactId, Named>,
}

impl Names<'_> {
    fn note(&mut self, id: ArtifactId, way: Way, at: (usize, usize), address: &str) {
        if Some(&id) == self.own || (self.by_id.len() >= MAX_NAMED && !self.by_id.contains_key(&id))
        {
            return;
        }
        let n = self.by_id.entry(id).or_insert_with(|| Named {
            first: at,
            ways: BTreeMap::new(),
        });
        n.first = n.first.min(at);
        n.ways
            .entry(way)
            .or_insert_with(|| (at.0, address.to_string()));
    }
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

/// The ID a path that starts with `rest` has for its first segment.
fn segment_id(rest: &str) -> Option<ArtifactId> {
    leading_id(rest).filter(|id| !in_segment(&rest[id.as_str().len()..]))
}

impl Framing<'_> {
    /// The clax whose site origin `text` starts with, `/` written as
    /// `slash`.
    fn site_at(&self, text: &str, slash: &str) -> Option<ArtifactId> {
        let scheme = format!("{}://", self.site.scheme).replace('/', slash);
        let id = leading_id(text.strip_prefix(&scheme)?)?;
        let origin = self.site.origin(&id).replace('/', slash);
        text.strip_prefix(&origin)
            .is_some_and(|after| !in_origin(after))
            .then_some(id)
    }

    /// The clax a frame's `src` names, and the way: by its shell address,
    /// given too, or that address's path alone; or by its site.
    fn framed(&self, src: &str) -> Option<(ArtifactId, Way, String)> {
        for shell in self.site.shells.iter().map(String::as_str).chain([""]) {
            let prefix = format!("{shell}/a/");
            if let Some(id) = src.strip_prefix(&prefix).and_then(segment_id) {
                let address = format!("{prefix}{id}");
                return Some((id, Way::FramesShell, address));
            }
        }
        Some((self.site_at(src, "/")?, Way::FramesSite, String::new()))
    }

    /// Every way `pages` name other claxen, of the pages that hold a frame
    /// ([`has_frame`]). Addresses are read as written and as JSON may write
    /// them, each `/` as `\/`. Every frame's `src` is read before any text,
    /// so what the text names never takes the place of one. A page is read
    /// once for each spelling, so the work is in proportion to its length.
    fn names<'p>(
        &self,
        pages: impl IntoIterator<Item = (&'p str, &'p str)>,
    ) -> (Vec<&'p str>, Names<'_>) {
        let mut names = Names {
            own: self.own,
            by_id: HashMap::new(),
        };
        let pages: Vec<_> = pages.into_iter().filter(|(_, t)| has_frame(t)).collect();
        for (page, (_, text)) in pages.iter().enumerate() {
            for (at, src) in frame_srcs(text) {
                if let Some((id, way, address)) = self.framed(src) {
                    names.note(id, way, (page, at), &address);
                }
            }
        }
        for (page, (_, text)) in pages.iter().enumerate() {
            for slash in ["/", "\\/"] {
                for shell in &self.site.shells {
                    let prefix = format!("{shell}/a/");
                    let written = prefix.replace('/', slash);
                    for (at, _) in text.match_indices(&written) {
                        if let Some(id) = segment_id(&text[at + written.len()..]) {
                            let address = format!("{prefix}{id}");
                            names.note(id, Way::Shell, (page, at), &address);
                        }
                    }
                }
                let scheme = format!("{}://", self.site.scheme).replace('/', slash);
                for (at, _) in text.match_indices(&scheme) {
                    if let Some(id) = self.site_at(&text[at..], slash) {
                        names.note(id, Way::Site, (page, at), "");
                    }
                }
            }
            for (at, quote) in text.match_indices(['"', '\'', '`']) {
                let rest = &text[at + 1..];
                if let Some(id) = leading_id(rest)
                    && rest[id.as_str().len()..].starts_with(quote)
                {
                    names.note(id, Way::Id, (page, at), "");
                }
                for path in ["/a/", "\\/a\\/"] {
                    if let Some(rest) = rest.strip_prefix(path)
                        && let Some(id) = leading_id(rest)
                        && rest[id.as_str().len()..].starts_with(quote)
                    {
                        let address = format!("/a/{id}");
                        names.note(id, Way::Shell, (page, at), &address);
                    }
                }
            }
        }
        (pages.into_iter().map(|(path, _)| path).collect(), names)
    }

    /// The other claxen the version's `pages` (each a path and its HTML)
    /// name in a way they cannot be framed, of the pages that hold a frame
    /// ([`has_frame`]), each by the first of these that holds:
    ///
    /// 1. a frame's `src` is its shell address, `<shell>/a/<ID>`, which is
    ///    for a link and refused in a frame, or that path alone, which does
    ///    not lead to it from the page's own site;
    /// 2. a frame's `src` is on its site, which the version does not
    ///    declare in `frame.sites`;
    /// 3. the text, markup and inline scripts alike, holds its shell
    ///    address, or that path as a quoted string. A clax the version
    ///    declares, and that the pages also name by its site or by its ID as
    ///    a quoted string, is passed over: the address is then taken for a
    ///    link beside the frame;
    /// 4. the text holds its site origin, undeclared;
    /// 5. the text holds its ID as a quoted string, undeclared.
    ///
    /// The first two are certain, the next two conditional, the last a
    /// candidate ([`FrameFindings`]). An [`Framing::unrestricted`] artifact
    /// needs to declare nothing, so 2, 4 and 5 do not hold for it, and 3 is
    /// read as if it declared every clax. The artifact itself is never
    /// named. The first [`MAX_NAMED`] distinct claxen are read, those of
    /// every frame's `src` before those of the text, and at most
    /// [`MAX_FINDINGS`] are certain or conditional.
    #[must_use]
    pub fn findings<'p>(
        &self,
        pages: impl IntoIterator<Item = (&'p str, &'p str)>,
    ) -> FrameFindings {
        let (paths, names) = self.names(pages);
        let sites = frame_sites(self.declared);
        let mut named: Vec<_> = names.by_id.into_iter().collect();
        named.sort_by_key(|(_, n)| n.first);
        let mut out = FrameFindings::default();
        for (id, n) in named {
            let declared = sites.contains(&id);
            let needs_none = declared || self.unrestricted;
            let elsewhere = [Way::FramesSite, Way::Site, Way::Id]
                .iter()
                .any(|w| n.ways.contains_key(w));
            let Some((way, (page, address))) = n.ways.iter().find(|(way, _)| match way {
                Way::FramesShell => true,
                Way::Shell => !(needs_none && elsewhere),
                Way::FramesSite | Way::Site | Way::Id => !needs_none,
            }) else {
                continue;
            };
            let list = match way {
                Way::FramesShell | Way::FramesSite => &mut out.certain,
                Way::Shell | Way::Site => &mut out.conditional,
                Way::Id => &mut out.candidates,
            };
            list.push(FrameFinding {
                path: paths[*page].to_string(),
                message: self.message(&id, *way, address, declared),
                id,
            });
        }
        out.certain.truncate(MAX_FINDINGS);
        out.conditional.truncate(MAX_FINDINGS - out.certain.len());
        out
    }

    fn message(&self, id: &ArtifactId, way: Way, address: &str, declared: bool) -> String {
        let root = format!("{}/", self.site.origin(id));
        let by = if address.starts_with('/') {
            format!("by the path {address}, which does not lead to it from a page's own site")
        } else {
            format!(
                "by its shell address, {address}, which is for a link and is blocked in a frame"
            )
        };
        let wrong = match way {
            Way::FramesShell => format!("this page frames clax {id} {by}"),
            Way::FramesSite => format!(
                "this page frames clax {id}, which this version does not declare in frame.sites, so the frame is blocked"
            ),
            Way::Shell => format!("this page names clax {id} {by}"),
            Way::Site | Way::Id => format!(
                "this page names clax {id}, which this version does not declare in frame.sites, so a frame of it is blocked"
            ),
        };
        let when = match way {
            Way::FramesShell | Way::FramesSite => ": ",
            Way::Shell | Way::Site | Way::Id => ". If this page shows it in an <iframe>: ",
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
            "{wrong}{when}frame its site root, {root}{declare}; and clax {id} must declare {} (or \"*\"), if it does not yet",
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

    /// The findings of `pages`, `path:ID` each: certain, conditional and
    /// candidates.
    fn found(f: Framing<'_>, pages: &[(&str, &str)]) -> [Vec<String>; 3] {
        let f = f.findings(pages.iter().copied());
        [f.certain, f.conditional, f.candidates].map(|l| {
            l.iter()
                .map(|f| format!("{}:{}", f.path, f.id))
                .collect::<Vec<_>>()
        })
    }

    #[test]
    fn a_page_is_told_of_each_clax_it_cannot_frame() {
        let none = json!({});
        let sites_b = json!({"frame": {"sites": [B]}});
        // The address the page contract has a page make of another's ID.
        let made = format!(
            "<iframe id=f></iframe><script>f.src = location.protocol + \"//\" + location.host.replace(/^[^.]+/, \"{B}\") + \"/\";</script>"
        );
        let open = format!("<a href=\"https://clax.example/a/{B}\">Open</a>");
        // What it shows, the instance, the declaration, the page, and what
        // is certain, conditional and a candidate.
        let cases = [
            (
                "the shell address in a script's string",
                hosted(),
                &none,
                format!(
                    "<iframe id=f></iframe><script>const g = {{url: \"https://clax.example/a/{B}\"}}; f.src = g.url;</script>"
                ),
                ["", B, ""],
            ),
            (
                "the shell address and the site as JSON may write them",
                hosted(),
                &none,
                format!(
                    r#"<iframe id=f></iframe><script>["https:\/\/clax.example\/a\/{B}", "https:\/\/{C}.clax.run\/"]</script>"#
                ),
                ["", "BC", ""],
            ),
            (
                "a frame of the shell address, on the other loopback name",
                local(),
                &none,
                format!("<IFRAME title=x SRC = 'http://127.0.0.1:7480/a/{B}?v=2'></IFRAME>"),
                [B, "", ""],
            ),
            (
                "a frame of the shell address of a declared clax",
                hosted(),
                &sites_b,
                format!("<iframe src=https://clax.example/a/{B}></iframe>"),
                [B, "", ""],
            ),
            (
                "a frame of the shell address's path",
                hosted(),
                &sites_b,
                format!("<iframe src=\"/a/{B}\"></iframe><frame src=\"/a/{C}#x\">"),
                ["BC", "", ""],
            ),
            (
                "a frame of an undeclared site",
                local(),
                &none,
                format!("<iframe src=\"http://{B}.localhost:7480/\"></iframe>"),
                [B, "", ""],
            ),
            (
                "an undeclared site in a script's string, in the app",
                app(),
                &none,
                format!("<iframe></iframe><script>const u = 'clax://{B}.c';</script>"),
                ["", B, ""],
            ),
            (
                "a declared site",
                hosted(),
                &sites_b,
                format!("<iframe src=\"https://{B}.clax.run/\"></iframe>"),
                ["", "", ""],
            ),
            (
                "a declared site, and a link to open it in Clax",
                hosted(),
                &sites_b,
                format!("{open}<iframe src=\"https://{B}.clax.run/\"></iframe>"),
                ["", "", ""],
            ),
            (
                "a declared clax's address made at run time, and a link to it",
                hosted(),
                &sites_b,
                format!("{open}{made}"),
                ["", "", ""],
            ),
            (
                "a declared clax's shell address set by a script",
                hosted(),
                &sites_b,
                format!(
                    "<iframe id=f></iframe><script>const games = [{{url: \"https://clax.example/a/{B}\"}}]; f.src = games[0].url;</script>"
                ),
                ["", B, ""],
            ),
            (
                "the shell address's path in a script's string",
                hosted(),
                &sites_b,
                format!(
                    r#"<iframe id=f></iframe><script>f.src = "/a/{B}"; ["\/a\/{C}", "/a/{A}", "/b/a/{C}", "/a/{C}/x"]</script>"#
                ),
                ["", "BC", ""],
            ),
            (
                "an undeclared clax's address made at run time",
                hosted(),
                &none,
                made.clone(),
                ["", "", B],
            ),
            (
                "the same beside a link: one finding",
                hosted(),
                &none,
                format!("{made}{open}"),
                ["", B, ""],
            ),
            (
                "a link beside a frame of the page's own",
                hosted(),
                &none,
                format!("{open}<iframe srcdoc=\"<p>x\"></iframe>"),
                ["", B, ""],
            ),
            (
                "frames that are no markup of the page, or show a srcdoc",
                hosted(),
                &none,
                format!(
                    "<!-- <iframe src=\"https://clax.example/a/{B}\"></iframe> --><script>'<iframe src=\"https://clax.example/a/{B}\">'</script><iframe srcdoc=\"<p>\" src=\"https://clax.example/a/{B}\"></iframe>"
                ),
                ["", B, ""],
            ),
            (
                "each clax once, in the order named",
                hosted(),
                &none,
                format!(
                    "https://{C}.clax.run/ <iframe src=\"https://clax.example/a/{B}\"></iframe> https://{C}.clax.run/x https://clax.example/a/{B}"
                ),
                [B, C, ""],
            ),
            (
                "no frame: an object's source is blocked whatever is declared",
                hosted(),
                &none,
                format!(
                    "<iframes><object data=\"https://{B}.clax.run/\"></object><embed src=\"https://{B}.clax.run/\">{open}"
                ),
                ["", "", ""],
            ),
            (
                "the page's own addresses",
                hosted(),
                &none,
                format!(
                    "<iframe src=\"https://{A}.clax.run/x\"></iframe> https://clax.example/a/{A} \"{A}\""
                ),
                ["", "", ""],
            ),
            (
                "addresses of nothing here",
                hosted(),
                &none,
                format!(
                    "<iframe src=\"https://clax.example/a/{B}x\"></iframe> https://clax.example/a/é{B} https://{B}.clax.run.example/ https://{B}.clax.run:81/ https://other.example/a/{B} http://{B}.localhost:7480/ \"{B}' \"{B}x\" \"é{B}\""
                ),
                ["", "", ""],
            ),
            (
                "markup left open",
                hosted(),
                &none,
                format!("<iframe src=\"https://clax.example/a/{B}"),
                [B, "", ""],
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
            let want = want.map(|w| {
                let ids = if w == "BC" { vec![B, C] } else { vec![w] };
                ids.into_iter()
                    .filter(|i| !i.is_empty())
                    .map(|i| format!("index.html:{i}"))
                    .collect::<Vec<_>>()
            });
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
        let address = format!("http://localhost:7480/a/{B}");
        let ends = format!(
            "frame its site root, http://{B}.localhost:7480/; declare {{\"frame\":{{\"sites\":[\"{B}\"]}}}} in this clax's clax.json, which its person then approves in Clax; and clax {B} must declare {{\"frame\":{{\"share\":[\"{A}\"]}}}} (or \"*\"), if it does not yet"
        );
        let said = |f: Framing<'_>, html: &str| {
            let f = f.findings([("a.html", html)]);
            let all = [f.certain, f.conditional, f.candidates].concat();
            assert_eq!(all.len(), 1, "{html}: {all:?}");
            all[0].message.clone()
        };
        let shell = format!("<iframe src=\"{address}\"></iframe>");
        let undeclared =
            "which this version does not declare in frame.sites, so a frame of it is blocked";
        for (html, starts) in [
            (
                shell.clone(),
                format!(
                    "this page frames clax {B} by its shell address, {address}, which is for a link and is blocked in a frame: "
                ),
            ),
            (
                format!("<iframe src=\"http://{B}.localhost:7480/\"></iframe>"),
                format!(
                    "this page frames clax {B}, which this version does not declare in frame.sites, so the frame is blocked: "
                ),
            ),
            (
                format!("<iframe></iframe>{address}"),
                format!(
                    "this page names clax {B} by its shell address, {address}, which is for a link and is blocked in a frame. If this page shows it in an <iframe>: "
                ),
            ),
            (
                format!("<iframe src='/a/{B}'></iframe>"),
                format!(
                    "this page frames clax {B} by the path /a/{B}, which does not lead to it from a page's own site: "
                ),
            ),
            (
                format!("<iframe></iframe>'/a/{B}'"),
                format!(
                    "this page names clax {B} by the path /a/{B}, which does not lead to it from a page's own site. If this page shows it in an <iframe>: "
                ),
            ),
            (
                format!("<iframe></iframe>http://{B}.localhost:7480"),
                format!(
                    "this page names clax {B}, {undeclared}. If this page shows it in an <iframe>: "
                ),
            ),
            (
                format!("<iframe></iframe>'{B}'"),
                format!(
                    "this page names clax {B}, {undeclared}. If this page shows it in an <iframe>: "
                ),
            ),
        ] {
            assert_eq!(said(f, &html), format!("{starts}{ends}"), "{html}");
        }
        // What is declared already is kept; a clax with no ID yet says so.
        let sites = json!({"frame": {"sites": [B]}});
        let kept = said(
            Framing {
                declared: &sites,
                ..f
            },
            &shell,
        );
        assert!(kept.contains("; keep {\"frame\":"), "{kept}");
        // What needs no declaration is told of a shell address alone.
        let open = Framing {
            unrestricted: true,
            own: None,
            ..f
        };
        let free = format!("<iframe src=\"http://{B}.localhost:7480/\"></iframe>'{B}'{address}");
        assert_eq!(
            open.findings([("a.html", free.as_str())]),
            FrameFindings::default()
        );
        let told = said(open, &shell);
        assert!(!told.contains("\"sites\""), "{told}");
        assert!(told.contains("[\"<this clax's ID>\"]"), "{told}");
    }

    /// The `n`th of many IDs.
    fn nth(n: usize) -> String {
        format!("8r4m0na{n:05}")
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
        let many = |each: &dyn Fn(String) -> String| -> String {
            (0..MAX_NAMED * 4).map(|n| each(nth(n))).collect()
        };
        // However many the pages name, no more than so many are kept, and
        // what is said of one kept still grows.
        let mut html = many(&|i| format!("<iframe></iframe>https://clax.example/a/{i} '{i}'"));
        html.push_str(&format!("https://{}.clax.run/", nth(0)));
        let (_, names) = f.names([("a.html", html.as_str())]);
        assert_eq!(names.by_id.len(), MAX_NAMED);
        assert_eq!(names.by_id[&id(&nth(0))].ways.len(), 3);
        let [certain, conditional, candidates] = found(f, &[("a.html", &html)]);
        assert_eq!(
            [certain.len(), conditional.len(), candidates.len()],
            [0, MAX_FINDINGS, 0]
        );
        let html = many(&|i| format!("<iframe src='https://clax.example/a/{i}'></iframe>"));
        let html = format!("<iframe src='/a/{B}'></iframe>https://{C}.clax.run/{html}");
        let [certain, conditional, _] = found(f, &[("a.html", &html)]);
        assert_eq!([certain.len(), conditional.len()], [MAX_FINDINGS, 0]);
        let html = many(&|i| format!("<iframe></iframe>'{i}'"));
        assert_eq!(found(f, &[("a.html", &html)])[2].len(), MAX_NAMED);
        // What the text names takes no place from a later page's frame.
        let last = format!("<iframe src='https://clax.example/a/{B}'></iframe>");
        assert_eq!(
            found(f, &[("a.html", &html), ("b.html", &last)])[0],
            [format!("b.html:{B}")]
        );

        let site = format!("<iframe src=\"https://{B}.clax.run/\"></iframe>");
        let shell = format!("<iframe src=\"https://clax.example/a/{B}\"></iframe>");
        assert_eq!(
            found(f, &[("a.html", &site), ("b.html", &shell)])[0],
            [format!("b.html:{B}")]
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
