//! What a publish tells its publisher of the claxen the version's pages
//! frame ([`warnings`]), for the publish routes and ClaxBot's: advice in
//! the answer's `warnings`, never a refusal.

use clax_core::framing::{Framing, MAX_FINDINGS, SiteFraming, not_shared};
use clax_core::model::Artifact;
use clax_core::publish::{FileChange, ValidatedPublish};
use clax_core::{ArtifactId, CoreError};
use clax_store::Store;
use clax_store::site_sessions::ContentSecurityPolicy;
use serde_json::Value;

/// `bytes`, the file `path` of type `content_type`, as text when it is a
/// page that holds a frame ([`clax_core::framing::has_frame`]).
pub(crate) fn framing_page<'a>(content_type: &str, bytes: &'a [u8]) -> Option<&'a str> {
    if !content_type.starts_with("text/html") {
        return None;
    }
    std::str::from_utf8(bytes)
        .ok()
        .filter(|t| clax_core::framing::has_frame(t))
}

/// The pages `p` puts that hold a frame, by path.
pub(crate) fn put_pages(p: &ValidatedPublish) -> Vec<(String, String)> {
    p.files
        .iter()
        .filter_map(|(path, change)| match change {
            FileChange::Put(f) => {
                framing_page(&f.content_type, &f.bytes).map(|text| (path.clone(), text.to_string()))
            }
            FileChange::Remove => None,
        })
        .collect()
}

/// What the publisher of a version of `own` that declares `declared` is
/// told of the claxen it frames: what `pages` name in a way they cannot
/// frame ([`Framing::findings`], each after its page's path: the certain,
/// then the conditional, then the candidates that are claxen, at most
/// [`MAX_FINDINGS`]), then each other clax of its `frame.sites` whose
/// active declaration does not let `own` frame it ([`not_shared`]). Of the
/// candidates and of the latter, one that `readable` says the publisher may
/// not read is passed over as one that does not exist is, so nothing here
/// tells them apart. A draft among the latter is said to be one: no other
/// clax frames it, whatever it declares ([`Store::site_policy`]).
///
/// # Errors
/// The store's, and `readable`'s.
pub(crate) fn warnings(
    st: &Store,
    site: &SiteFraming,
    own: &ArtifactId,
    declared: &Value,
    pages: &[(String, String)],
    readable: impl Fn(&Artifact) -> Result<bool, CoreError>,
) -> Result<Vec<String>, CoreError> {
    let sites = clax_core::frame::frame_sites(declared);
    if pages.is_empty() && sites.is_empty() {
        return Ok(Vec::new());
    }
    let reads = |id: &ArtifactId| match st.get_artifact(id)? {
        Some(a) => readable(&a),
        None => Ok(false),
    };
    let read = Framing {
        own: Some(own),
        site,
        declared,
        unrestricted: st.content_security_policy(own)? == ContentSecurityPolicy::Unrestricted,
    }
    .findings(pages.iter().map(|(p, t)| (p.as_str(), t.as_str())));
    let mut found = [read.certain, read.conditional].concat();
    for f in read.candidates {
        if found.len() < MAX_FINDINGS && reads(&f.id)? {
            found.push(f);
        }
    }
    let mut out: Vec<String> = found
        .iter()
        .map(|f| format!("{}: {}", f.path, f.message))
        .collect();
    for other in sites {
        if found.iter().any(|f| f.id == other) || !reads(&other)? {
            continue;
        }
        if st.is_hidden(other.as_str()) {
            out.push(format!(
                "clax {other} is a draft, so a frame of it is blocked, whatever it declares"
            ));
        } else {
            out.extend(not_shared(
                own,
                &other,
                &st.site_policy(&other)?.capabilities,
            ));
        }
    }
    Ok(out)
}
