//! A clax's packs as its own page loads them (the Pack API reference,
//! 8.11): on the artifact's site alone (`super::site_api`), under its
//! access check, so a link viewer, a guest, a visitor of a site open to
//! the world and the owner each get what the page gets. The public host
//! has no such route: only the page loads a pack's library.
//!
//! - `GET /_clax/api/packs/<name>?version=<n>`: the pack `<name>` of
//!   version `n`, `{name, clax_pack, hash, data, pack_data_changed,
//!   needs, surface, library, self_prefixes, module}`: its Pack API
//!   version, its hash and `data`, why its library may not write now under
//!   the 9.4 rule (`clax_store::pack_approvals::data_changed` against the
//!   pack in force on the clax: a message starting `pack_data_changed`,
//!   `null` when it may; with no hash of the pack in force, as before any
//!   approval, there is no newer shape and it may), `pack.json`'s `needs`
//!   (`{db: {read, write}, packs}`),
//!   its surface in the canonical manifest notation, the operations its
//!   library answers, the collection prefixes the clax's db rules in
//!   force keep private to each viewer (`data/users` first; 3.2), and the
//!   site API path of its module (`packs/<name>/lib.mjs?version=<n>&sha256=<hex>`,
//!   the SHA-256 of the module's text, `null` when it has no library).
//!   `no-store`: `pack_data_changed` and the rules move.
//! - `GET /_clax/api/packs/<name>/lib.mjs?version=<n>`: that pack's
//!   library as the page's module (`clax_pack::page_module`),
//!   `text/javascript`, cached by the browser for good, private to it: its
//!   address names the SHA-256 of its text, which a request must give
//!   (`sha256`), so a Clax that makes the module otherwise serves it at
//!   another address.
//!
//! Both 404 for a version that does not exist, a name that is no pack
//! that version carries, and on the hosted Worker, where no version
//! carries one; a module 404s for a pack without a library. A missing or
//! malformed `version` (anything but a canonical decimal from 1) is 400
//! `invalid_argument`; a module whose `sha256` is not its text's is 404;
//! any method but `GET` 405. Only what the version's own files hold is served: the module is
//! made by Clax from that version's `lib.js`, never from text a request
//! carries.

use axum::http::StatusCode;
use axum::response::Response;
use clax_core::ArtifactId;
use clax_http::error::ApiError;
use clax_http::state::AppState;

/// Answers site API path `packs/<rest>` of artifact `id` with `query`
/// (the request's query string), for a `GET` (`get`).
///
/// # Errors
/// The refusals the module documentation lists.
pub async fn answer(
    s: &AppState,
    id: &ArtifactId,
    rest: &str,
    query: Option<&str>,
    get: bool,
) -> Result<Response, ApiError> {
    if !get {
        return Err(ApiError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed",
            "this route takes GET",
        ));
    }
    let (name, module) = match rest.split_once('/') {
        None => (rest.to_string(), false),
        Some((name, "lib.mjs")) => (name.to_string(), true),
        Some(_) => return Err(ApiError::not_found()),
    };
    let n = version_of(query)?;
    let sha = module.then(|| param(query, "sha256")).flatten();
    found(s, id, name, n, module.then(|| sha.unwrap_or_default())).await
}

/// The value of `key` in `query`, when it is there once.
fn param<'q>(query: Option<&'q str>, key: &str) -> Option<&'q str> {
    let mut found = None;
    for pair in query.unwrap_or_default().split('&') {
        if let Some(v) = pair.strip_prefix(key).and_then(|r| r.strip_prefix('=')) {
            if found.is_some() {
                return None;
            }
            found = Some(v);
        }
    }
    found
}

/// `version=<n>` of `query`.
fn version_of(query: Option<&str>) -> Result<u32, ApiError> {
    let bad = || {
        ApiError::bad_request(
            "invalid_argument",
            "a pack is read at a version: ?version=<n>, a version of this artifact",
        )
    };
    let mut n = None;
    for pair in query.unwrap_or_default().split('&') {
        if let Some(v) = pair.strip_prefix("version=") {
            if n.is_some() {
                return Err(bad());
            }
            // The canonical decimal only: no sign, no leading zero.
            if v.is_empty() || v.starts_with('0') || !v.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            n = Some(v.parse::<u32>().map_err(|_| bad())?);
        }
    }
    n.filter(|n| *n > 0).ok_or_else(bad)
}

#[cfg(target_arch = "wasm32")]
async fn found(
    _s: &AppState,
    _id: &ArtifactId,
    _name: String,
    _n: u32,
    _module: Option<&str>,
) -> Result<Response, ApiError> {
    // The Worker's store refuses every version that lists a pack.
    Err(ApiError::not_found())
}

#[cfg(not(target_arch = "wasm32"))]
async fn found(
    s: &AppState,
    id: &ArtifactId,
    name: String,
    n: u32,
    module: Option<&str>,
) -> Result<Response, ApiError> {
    use axum::http::{HeaderValue, header};
    use axum::response::IntoResponse;
    use clax_core::CoreError;
    use serde_json::json;
    let id = id.clone();
    let view = s
        .store_call_async(move |st| async move {
            let packs = crate::packs::page_packs(&st, &id, n).await?;
            let Some(pack) = packs.iter().find(|p| p.name == name).cloned() else {
                return Err(CoreError::NotFound);
            };
            let in_force = st.packs_in_force(&id)?.into_iter().find(|p| p.name == name);
            let changed = clax_store::pack_approvals::data_changed(
                &pack.name,
                in_force.as_ref().map(|p| (p.hash.as_str(), p.data)),
                &pack.hash,
                pack.data,
            );
            let rules = clax_core::db::Rules::from_capabilities(&st.doc_capabilities(&id)?)
                .unwrap_or_default();
            let self_prefixes: Vec<String> =
                rules.self_prefixes().iter().map(|p| p.join("/")).collect();
            Ok((pack, changed, self_prefixes))
        })
        .await?;
    let (pack, changed, self_prefixes) = view;
    let sha = pack
        .module
        .as_ref()
        .map(|t| clax_core::audit::sha256_hex(t.as_bytes()));
    if let Some(asked) = module {
        let (Some(text), Some(sha)) = (pack.module, sha) else {
            return Err(ApiError::not_found());
        };
        if asked != sha {
            return Err(ApiError::not_found());
        }
        let mut res = text.into_response();
        let h = res.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        );
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=31536000, immutable"),
        );
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        return Ok(res);
    }
    let module_path =
        sha.map(|sha| format!("packs/{}/lib.mjs?version={n}&sha256={sha}", pack.name));
    let mut res = axum::Json(json!({
        "name": pack.name,
        "clax_pack": pack.clax_pack,
        "hash": pack.hash,
        "data": pack.data,
        "pack_data_changed": changed,
        "needs": pack.needs,
        "surface": pack.surface,
        "library": pack.library,
        "self_prefixes": self_prefixes,
        "module": module_path,
    }))
    .into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
