//! The first-load data the daemon puts into `artifact.html` for `/a/…`
//! (spec §8 Time to usable): the bootstrap block, the page title and the
//! content frame, opened on its site's handshake
//! (`/_clax/session/start`, `crate::routes::site`). String injection at
//! comment markers the shell build keeps; no template engine.

use super::route::ShellRoute;
use axum::http::{HeaderMap, header};
use clax_http::error::ApiError;
use clax_http::state::AppState;
use clax_http::views::artifact::with_owner;
use serde_json::{Value, json};

/// The permissions the content frame delegates, as `FRAME_ALLOW` in
/// `web/shell/src/view/frame-host.ts`.
pub const FRAME_ALLOW: &str = "clipboard-write; fullscreen; storage-access";
/// Where a shell entry (`artifact.html`, `index.html`) takes its bootstrap
/// block ([`boot_script`]); removed when there is none.
pub const BOOT_MARK: &str = "<!--clax:boot-->";
const FRAME_MARK: &str = "<!--clax:frame-->";
const TITLE_MARK: &str = "<h1></h1>";
const TAB_TITLE_MARK: &str = "<title>Clax</title>";

/// What goes into `artifact.html`: the bootstrap JSON (already escaped by
/// [`script_json`]), the frame's markup when the page exists, the title
/// (the heading's, and the tab's as `<title> · Clax`).
pub struct Injected {
    pub boot: String,
    pub frame: Option<String>,
    pub title: String,
}

/// `v` as JSON safe inside a `<script>` element: `<`, `>`, `&`, U+2028 and
/// U+2029 (which occur only inside JSON strings) become `\u` escapes.
pub fn script_json(v: &Value) -> String {
    let s = serde_json::to_string(v).expect("a JSON value serialises");
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c => out.push(c),
        }
    }
    out
}

/// Escapes text for an HTML element or a double- or single-quoted attribute.
pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// JavaScript's `encodeURIComponent`.
pub fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Where the frame shows `file` of version `n`, as `pageSrc` in
/// `web/shell/src/origin.ts`: on the artifact's site origin `site`, under
/// `/_clax/v/<n>/`, each segment of `file` encoded.
pub fn page_src(site: &str, n: u64, file: &str) -> String {
    let root = format!("{site}/_clax/v/{n}/");
    if file == "index.html" {
        return root;
    }
    root + &file
        .split('/')
        .map(encode_component)
        .collect::<Vec<_>>()
        .join("/")
}

/// The handshake that opens `target` (an address on the site origin `site`)
/// in the frame, as `startSrc` in `web/shell/src/origin.ts`: the site's
/// `/_clax/session/start`, with `target`'s path as `next`.
pub fn start_src(site: &str, target: &str) -> String {
    let next = target
        .strip_prefix(site)
        .filter(|n| n.starts_with('/'))
        .unwrap_or("/");
    format!("{site}/_clax/session/start?next={}", encode_component(next))
}

/// The name the Clax app's inspect view gives its content frame
/// (`INSPECT_FRAME` in `web/bridge/src/protocol.ts`): the page's bridge keeps
/// its errors from its first script only in a frame so named.
pub const INSPECT_FRAME: &str = "clax-inspect";
/// The name the Clax app's migration view gives its content frame
/// (`MIGRATE_FRAME` in `web/bridge/src/protocol.ts`): the page's bridge ends
/// the page's markup before any of it runs only in a frame so named.
pub const MIGRATE_FRAME: &str = "clax-migrate";

/// Whether a shell URL's query asks for the Clax app's inspect view, as the
/// shell reads it (`inspectQuery` in `web/shell/src/route.ts`): the first
/// `app` is `1` and the first `inspect` is `1`.
pub fn inspect_query(query: Option<&str>) -> bool {
    let Some(q) = query else { return false };
    let first = |key: &str| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    first("app").as_deref() == Some("1") && first("inspect").as_deref() == Some("1")
}

/// The content frame's name for a shell URL's query, as `frameName` in
/// `web/shell/src/view/frame-host.ts` gives it: [`MIGRATE_FRAME`] in the
/// migration view (the inspect view's query with the first `migrate` `1`),
/// [`INSPECT_FRAME`] in the inspect view, none elsewhere.
pub fn frame_name(query: Option<&str>) -> Option<&'static str> {
    if !inspect_query(query) {
        return None;
    }
    let migrate = query.and_then(|q| {
        url::form_urlencoded::parse(q.as_bytes())
            .find(|(k, _)| k == "migrate")
            .map(|(_, v)| v.into_owned())
    });
    Some(if migrate.as_deref() == Some("1") {
        MIGRATE_FRAME
    } else {
        INSPECT_FRAME
    })
}

/// The content frame's markup, with the attributes `FrameHost.show` in
/// `web/shell/src/view/frame-host.ts` gives it, named `name`
/// ([`frame_name`]), so the shell adopts it in the inspect and migration
/// views too.
pub fn frame_html(src: &str, name: Option<&str>) -> String {
    let name = match name {
        Some(n) => format!(" name=\"{}\"", html_escape(n)),
        None => String::new(),
    };
    format!(
        "<iframe class=\"frame\"{name} aria-label=\"artifact content\" src=\"{}\" allow=\"{FRAME_ALLOW}\"></iframe>",
        html_escape(src)
    )
}

/// `host` (a `Host` header) split into its name and numeric port.
fn host_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
        _ => (host, None),
    }
}

/// The site hosts the shell frames, as the bootstrap's `site` names them
/// (`artifactOrigin` in `web/shell/src/origin.ts`): the site domain, the
/// public origin's scheme, and the request's port unless it is the scheme's
/// default. In an app that embeds the core, its content origins
/// ([`clax_http::state::EmbedOrigins::site_hosts`]), with no port.
pub fn site_of(s: &AppState, headers: &HeaderMap) -> Value {
    if let Some((scheme, domain)) = s.embed.as_ref().and_then(|e| e.site_hosts()) {
        return json!({"domain": domain, "scheme": scheme, "port": null});
    }
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let secure = clax_http::site_access::secure(s);
    let scheme = if secure { "https" } else { "http" };
    let default = if secure { 443 } else { 80 };
    let port = host_port(host)
        .1
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p != default);
    json!({"domain": s.sites().domain(), "scheme": scheme, "port": port})
}

/// Artifact `id`'s site origin under [`site_of`]'s `site`.
fn site_origin(site: &Value, id: &str) -> String {
    let scheme = site["scheme"].as_str().unwrap_or("http");
    let domain = site["domain"].as_str().unwrap_or("localhost");
    match site["port"].as_u64() {
        Some(p) => format!("{scheme}://{id}.{domain}:{p}"),
        None => format!("{scheme}://{id}.{domain}"),
    }
}

/// Removes the session IDs the artifact API carries (the owner session, and
/// the session that published each version): the shell never reads them, and
/// the bootstrap holds nothing that names a session.
fn without_sessions(artifact: Value, versions: Value) -> Value {
    let mut v = json!({"artifact": artifact, "versions": versions});
    clax_http::views::artifact::strip_sessions(&mut v);
    v
}

/// Everything `artifact.html` gets for `route`, or `None` when it names no
/// artifact the store has. The data is what an unauthenticated browser reads
/// from `GET /api/artifacts/<id>` (less its session IDs),
/// `GET /api/artifacts/<id>/threads?include_resolved=true` without the token
/// (no `clip_path`), and `GET /api/viewers/me` for the request's existing
/// viewer (the owner's for the owner cookie or a hosted session of the
/// owner's, see [`clax_http::identity`]); no threads for a hosted daemon's
/// person whose rights do not read comments there: never
/// the token or a cookie, and no viewer is created (but the owner's row,
/// made on first use).
pub async fn assemble(
    s: &AppState,
    route: ShellRoute,
    query: Option<&str>,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> Result<Option<Injected>, ApiError> {
    let ShellRoute::Artifact { id, version, file } = route else {
        return Ok(None);
    };
    // A hosted daemon's browser is the viewer its session signs in as; a
    // local daemon's owner browser holds an owner browser session.
    let who = clax_http::identity::Identity::from_parts(headers, extensions, &s.token);
    let owner_browser = who.is_owner();
    let codex = s.feedback_ctx().codex_push();
    let wakes = crate::routes::sessions::Wakes::of(s);
    let lookup = id.clone();
    let working = s.working.for_artifact(id.as_str());
    // The source of a fork is named for a reader who may read it, and
    // Fork offered as `GET /api/artifacts/<id>` offers it.
    let member = extensions
        .get::<clax_http::hosted::HostedRequest>()
        .and_then(|h| h.member.clone());
    let member_rights = member.as_ref().map(|m| m.rights.clone());
    let hosted_req = extensions
        .get::<clax_http::hosted::HostedRequest>()
        .cloned();
    let hosted = s.hosted.is_some();
    // Threads their own store holds, read there, every page of them.
    let mut held = None;
    if let Ok((clax_http::thread_host::Held::There, _guard)) =
        clax_rt::sendable(s.threads.hold(&id)).await
    {
        let (mut ts, mut sides, mut cursor) = (Vec::new(), Vec::new(), None);
        loop {
            let (page, side, next) = crate::routes::threads::held_threads(
                s,
                &id,
                clax_store::thread_calls::ThreadCall::List {
                    include_resolved: true,
                    cursor: cursor.take(),
                    limit: 200,
                },
            )
            .await?;
            ts.extend(page);
            sides.extend(side);
            match next {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        held = Some((ts, sides));
    }
    let found = s
        .store_call(move |st| {
            let Some(a) = st.get_artifact(&lookup)? else {
                return Ok(None);
            };
            let versions = st.list_versions(&lookup)?;
            let owner = match &a.owner_session_id {
                Some(sid) => st.get_session(sid)?,
                None => None,
            };
            // Each thread's delivery state as this browser reads it
            // (spec 2026-10-08 §10, §18).
            let viewer = who.browser_viewer(st)?;
            let reads = match &viewer {
                _ if owner_browser => clax_store::DeliveryViewer::Owner,
                Some(v) if v.person && v.person_revoked_at.is_none() => {
                    clax_store::DeliveryViewer::Person(v.public_id.clone())
                }
                _ => clax_store::DeliveryViewer::Visitor,
            };
            // A person whose rights do not read comments here gets none.
            let comments = clax_http::hosted::reads_comments(st, member.as_ref(), lookup.as_str())?;
            let mut threads = Vec::new();
            let mut cursor: Option<String> = None;
            if let (true, Some((ts, sides))) = (comments, &held) {
                threads = clax_http::views::thread::thread_views_held_as(
                    st, ts, sides, codex, false, &reads,
                )?;
            } else if comments {
                loop {
                    let (page, next) = st.list_threads(&lookup, true, cursor.as_deref(), 200)?;
                    threads.extend(clax_http::views::thread::thread_views_as(
                        st, &page, codex, false, &reads,
                    )?);
                    match next {
                        Some(c) => cursor = Some(c),
                        None => break,
                    }
                }
            }
            let attention = match &viewer {
                Some(v) => Some(st.attention(&v.id, &lookup)?),
                None => None,
            };
            let mut participants = st.participants(&lookup)?;
            crate::routes::sessions::Wakes::mark_with(
                wakes.for_viewer(&reads).as_ref(),
                &mut participants,
            );
            let mut artifact = with_owner(
                &a,
                owner.as_ref(),
                &working,
                &participants,
                clax_http::views::artifact::live_part(st, &a)?.as_ref(),
            );
            let caller = who.caller(st, None);
            // A caller who cannot be told is read as no one.
            let reader = crate::routes::artifacts::SourceReader::new(
                caller
                    .as_ref()
                    .map_or(clax_http::auth::Caller::Anonymous, Clone::clone),
                member.clone(),
                hosted,
            );
            if let Some(lineage) =
                crate::routes::artifacts::forked_from_view(st, &a, &reader, None)?
            {
                artifact["forked_from"] = lineage;
            }
            // Whether the caller may change its tags, as `GET
            // /api/artifacts/<id>` says.
            let may_tag = match &caller {
                Ok(c) => clax_http::agent::administers(st, c, a.id.as_str(), hosted)?,
                Err(_) => false,
            };
            artifact["may_tag"] = json!(may_tag);
            // Whether a hosted Clax counts visits to its site, for a caller
            // who administers it, as `GET /api/artifacts/<id>` says: the top
            // bar offers Analytics… where it is.
            if let Ok(c) = &caller
                && let Some(on) = crate::routes::analytics::field(st, c, &lookup, hosted)?
            {
                artifact["analytics"] = json!(on);
            }
            let may_approve = caller
                .as_ref()
                .is_ok_and(|c| crate::routes::permissions::may_approve(c, may_tag, hosted));
            // Whether the caller may resolve its threads, as `GET
            // /api/artifacts/<id>` says.
            let may_resolve = crate::routes::threads::browser_resolves(
                st,
                caller
                    .as_ref()
                    .unwrap_or(&clax_http::auth::Caller::Anonymous),
                member.as_ref(),
                hosted,
                a.id.as_str(),
            )?;
            artifact["may_resolve"] = json!(may_resolve);
            // The Content-Security-Policy Clax sends on its own content, as
            // `GET /api/artifacts/<id>` says.
            artifact["content_security_policy"] =
                json!(crate::routes::content_security_policy::of(st, &lookup)?);
            // Whether the caller may edit it, as `GET /api/artifacts/<id>`
            // says.
            artifact["may_edit"] = json!(crate::routes::artifacts::browser_edits(
                st,
                caller
                    .as_ref()
                    .unwrap_or(&clax_http::auth::Caller::Anonymous),
                member.as_ref(),
                hosted,
                a.id.as_str(),
            )?);
            let may_fork = match caller {
                Ok(c) if a.kind != clax_core::live::KIND_LIVE => {
                    crate::routes::artifacts::fork_refusal(st, &c, member_rights.as_deref(), &a.id)?
                        .is_none()
                }
                _ => false,
            };
            artifact["may_fork"] = json!(may_fork);
            // As `GET /api/artifacts/<id>` says.
            artifact["may_share"] = json!(crate::hosted::browser_may_share(
                st,
                hosted_req.as_ref(),
                a.id.as_str()
            )?);
            // As `GET /api/artifacts/<id>` says.
            crate::routes::app_bundles::stamp_app_fields(st, &a, &mut artifact)?;
            // As `GET /api/artifacts/<id>` says.
            crate::routes::app_bundles::stamp_capabilities(st, &a, may_approve, &mut artifact)?;
            // Who started it from a brief, as `GET /api/artifacts/<id>` says.
            if let Some(by) = st.brief_starters(&[a.id.as_str()])?.remove(&a.id) {
                artifact["brief"] =
                    json!({"by": clax_core::feedback::display_name(by.as_deref().unwrap_or(""))});
            }
            Ok(Some((a, artifact, versions, threads, viewer, attention)))
        })
        .await?;
    let Some((a, artifact_json, versions, threads, viewer, attention)) = found else {
        return Ok(None);
    };
    let n = version.unwrap_or(u64::from(a.current_version));
    let holds = versions
        .iter()
        .find(|v| u64::from(v.n) == n)
        .is_some_and(|v| file == "index.html" || v.files.contains_key(&file));
    // The frame opens on its site's handshake, which the shell completes
    // with a pass (`POST /api/artifacts/<id>/pass`).
    let site = site_of(s, headers);
    let frame = holds.then(|| {
        let origin = site_origin(&site, id.as_str());
        frame_html(
            &start_src(&origin, &page_src(&origin, n, &file)),
            frame_name(query),
        )
    });
    let artifact = without_sessions(
        artifact_json,
        serde_json::to_value(&versions).expect("versions serialise"),
    );
    let mut boot = json!({
        "v": 1,
        "artifact": artifact,
        "threads": threads,
        "viewer": viewer,
        "site": site,
    });
    if let Some(att) = attention {
        boot["attention"] = json!(att);
    }
    // As `GET /api/viewers/me` marks it.
    if owner_browser && boot["viewer"].is_object() {
        boot["viewer"]["owner"] = json!(true);
    }
    Ok(Some(Injected {
        boot: script_json(&boot),
        frame,
        title: a.title.clone(),
    }))
}

/// The block's `deciders`: what decides the top bar's optional controls
/// and the thread list's questions, each the JSON body its route answers
/// this browser, asked as the gallery's block asks its own
/// ([`super::gallery::ask_all`], through the daemon's whole router, as the
/// page's own `fetch`, within the same budget), with `status.<field>` that
/// route's status (no status: the field is `null` and the shell asks):
///
/// - `feedback`, `GET /_app/feedback/config` (the feedback menu);
/// - `bot`, `GET /api/me/bot` (ClaxBot's button and meter);
/// - `hosted`, `GET /api/hosted/me` (the more menu's legal links);
/// - `summary`, `GET /api/inbox/summary` (Inbox's count);
/// - `questions`, `GET /api/questions?status=open&limit=200` (the
///   questions at the top of the thread list);
/// - `clone`, `GET /api/artifacts/<id>/git-token` (Clone);
/// - `runs`, `GET /api/bot/runs?artifact=<id>` (ClaxBot's runs button);
///
/// and, as the gallery's block decides them, `inbox` (whether this browser
/// has an inbox, [`super::gallery::inbox`]) and `owner`: `true` where
/// `GET /api/token` answers `200` (the owner's browser; the token itself
/// never enters the block), `false` where it refuses (`401`, `403`), else
/// `null`. `None` where the gallery's block would be left out
/// ([`super::gallery::answers_as_shell`]).
pub async fn deciders(
    s: &AppState,
    instance: &crate::integrations::instance::Instance,
    id: &str,
    uri: &axum::http::Uri,
    headers: &HeaderMap,
    extensions: &axum::http::Extensions,
) -> Option<(Value, Vec<axum::http::HeaderValue>)> {
    use super::gallery::{Answer, answers_as_shell, ask_all, inbox};
    if !answers_as_shell(headers, uri, extensions) {
        return None;
    }
    let clone = format!("/api/artifacts/{}/git-token", encode_component(id));
    let runs = format!("/api/bot/runs?artifact={}", encode_component(id));
    let fields: [(&str, &str); 9] = [
        ("feedback", "/_app/feedback/config"),
        ("bot", "/api/me/bot"),
        ("hosted", "/api/hosted/me"),
        ("summary", "/api/inbox/summary"),
        ("questions", "/api/questions?status=open&limit=200"),
        ("clone", &clone),
        ("runs", &runs),
        ("viewer", "/api/viewers/me"),
        ("token", "/api/token"),
    ];
    let paths: Vec<&str> = fields.iter().map(|(_, p)| *p).collect();
    let budget = s.gallery_boot_budget.min(s.request_timeout);
    let mut answers: Vec<Answer> = ask_all(&instance.router(), &paths, headers, extensions, budget)
        .await
        .into_iter()
        .map(Result::unwrap_or_default)
        .collect();
    let mut cookies = Vec::new();
    for a in &mut answers {
        cookies.append(&mut a.cookies);
    }
    let token = answers.pop().expect("the token route was asked");
    let viewer = answers.pop().expect("the viewer route was asked");
    let mut status = serde_json::Map::new();
    let mut block = serde_json::Map::new();
    for ((name, _), a) in fields.iter().zip(answers) {
        if let Some(code) = a.status {
            status.insert((*name).into(), json!(code));
        }
        block.insert((*name).into(), a.body);
    }
    block.insert("inbox".into(), inbox(&viewer, token.status));
    let owner = match token.status {
        Some(200) => json!(true),
        Some(401 | 403) => json!(false),
        _ => Value::Null,
    };
    block.insert("owner".into(), owner);
    block.insert("status".into(), Value::Object(status));
    Some((Value::Object(block), cookies))
}

/// `boot` (a JSON object, as [`script_json`] writes it) with `key` set to
/// `value`, escaped as [`script_json`] escapes it.
pub fn with_field(boot: &str, key: &str, value: &Value) -> String {
    let Some(head) = boot.strip_suffix('}') else {
        return boot.to_string();
    };
    let sep = if head.trim_end().ends_with('{') {
        ""
    } else {
        ","
    };
    format!(
        "{head}{sep}{}:{}}}",
        script_json(&json!(key)),
        script_json(value)
    )
}

/// The `clax-embed` meta an embedding app's shell documents carry: the
/// transport the shell uses there (`host`: the app's channel) and the two
/// origins, as attribute-escaped JSON.
pub fn embed_meta(e: &clax_http::state::EmbedOrigins) -> String {
    let v = json!({"transport": "host", "shell": e.shell, "content": e.content});
    format!(
        "<meta name=\"clax-embed\" content=\"{}\">",
        html_escape(&v.to_string())
    )
}

/// The tag of the app's transport (`web/shell/src/transport.ts`, built on
/// its own) at `version` ([`super::transport_version`]): a classic script, so
/// it runs before the shell's modules, which replaces their `fetch` with the
/// app's channel. The URL names the version of the bytes, so a shell
/// document (never cached) always loads the transport of its own build.
pub fn transport_script(version: &str) -> String {
    if version.is_empty() {
        r#"<script src="/_clax/transport.js"></script>"#.to_string()
    } else {
        format!(r#"<script src="/_clax/transport.js?v={version}"></script>"#)
    }
}

/// `html` (a shell document) with [`embed_meta`] and then
/// [`transport_script`] at `transport` first in its `<head>`, so before any
/// other script, when the core is embedded (`embed`); else unchanged.
pub fn with_embed_meta(
    html: &str,
    embed: Option<&clax_http::state::EmbedOrigins>,
    transport: &str,
) -> String {
    let Some(e) = embed else {
        return html.to_string();
    };
    let meta = format!("{}{}", embed_meta(e), transport_script(transport));
    match html.find("<head>") {
        Some(at) => {
            let end = at + "<head>".len();
            format!("{}{meta}{}", &html[..end], &html[end..])
        }
        None => format!("{meta}{html}"),
    }
}

/// `template` (the built `artifact.html`) with `i` injected at its markers,
/// or with the markers removed when there is nothing to inject. Every
/// injected string is escaped (the title as HTML text, the bootstrap by
/// [`script_json`], the frame's `src` as an attribute), so none can form a
/// marker or close its element.
pub fn inject(template: &str, i: Option<&Injected>) -> String {
    let Some(i) = i else {
        return template
            .replacen(BOOT_MARK, "", 1)
            .replacen(FRAME_MARK, "", 1);
    };
    let title = html_escape(&i.title);
    template
        .replacen(TAB_TITLE_MARK, &format!("<title>{title} · Clax</title>"), 1)
        .replacen(TITLE_MARK, &format!("<h1>{title}</h1>"), 1)
        .replacen(FRAME_MARK, i.frame.as_deref().unwrap_or(""), 1)
        .replacen(BOOT_MARK, &boot_script(&i.boot), 1)
}

/// The bootstrap block of a shell entry: `json` (already escaped by
/// [`script_json`]) in the `clax-boot` element the shell reads
/// (`web/shell/src/view/boot.ts`, `web/shell/src/view/gallery-boot.ts`).
pub fn boot_script(json: &str) -> String {
    format!("<script type=\"application/json\" id=\"clax-boot\">{json}</script>")
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn page_src_agrees_with_the_shell() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../../web/shell/src/frame-src-cases.json"
        ))
        .unwrap();
        for c in cases.as_array().unwrap() {
            let site = c["site"].as_str().unwrap();
            let got = page_src(site, c["n"].as_u64().unwrap(), c["file"].as_str().unwrap());
            assert_eq!(got, c["src"].as_str().unwrap(), "{c}");
            assert_eq!(start_src(site, &got), c["start"].as_str().unwrap(), "{c}");
        }
    }

    #[test]
    fn the_frame_has_the_shells_attributes() {
        let host = include_str!("../../../../web/shell/src/view/frame-host.ts");
        for attr in [
            &format!("const FRAME_ALLOW = \"{FRAME_ALLOW}\";"),
            "const FRAME_LABEL = \"artifact content\";",
            "el.className = \"frame\";",
            "el.setAttribute(\"aria-label\", FRAME_LABEL);",
            "el.setAttribute(\"allow\", FRAME_ALLOW);",
        ] {
            assert!(host.contains(attr), "frame-host.ts no longer sets: {attr}");
        }
        assert!(
            !host.contains("setAttribute(\"sandbox\""),
            "frame-host.ts sandboxes a frame"
        );
        assert_eq!(
            frame_html("http://x.localhost:1/_clax/v/1/\"><b>", None),
            format!(
                "<iframe class=\"frame\" aria-label=\"artifact content\" src=\"http://x.localhost:1/_clax/v/1/&quot;&gt;&lt;b&gt;\" allow=\"{FRAME_ALLOW}\"></iframe>"
            )
        );
    }

    #[test]
    fn the_inspect_views_frame_is_named_as_frame_host_names_it() {
        let host = include_str!("../../../../web/shell/src/view/frame-host.ts");
        assert!(host.contains(
            "migrateQuery(location.search) ? MIGRATE_FRAME : inspecting() ? INSPECT_FRAME : null"
        ));
        let proto = include_str!("../../../../web/bridge/src/protocol.ts");
        assert!(proto.contains(&format!(
            "export const INSPECT_FRAME = \"{INSPECT_FRAME}\";"
        )));
        assert!(proto.contains(&format!(
            "export const MIGRATE_FRAME = \"{MIGRATE_FRAME}\";"
        )));
        assert_eq!(
            frame_html(
                "http://x.localhost:1/_clax/v/1/",
                frame_name(Some("app=1&inspect=1"))
            ),
            format!(
                "<iframe class=\"frame\" name=\"clax-inspect\" aria-label=\"artifact content\" src=\"http://x.localhost:1/_clax/v/1/\" allow=\"{FRAME_ALLOW}\"></iframe>"
            )
        );
        assert!(
            !frame_html("http://x.localhost:1/_clax/v/1/", frame_name(Some("app=1")))
                .contains("name=")
        );
        for (q, want) in [
            (Some("app=1&inspect=1&migrate=1"), Some(MIGRATE_FRAME)),
            (Some("migrate=1&inspect=1&app=1"), Some(MIGRATE_FRAME)),
            (Some("app=1&inspect=1&migrate=0"), Some(INSPECT_FRAME)),
            (Some("app=1&migrate=1"), None),
            (None, None),
        ] {
            assert_eq!(frame_name(q), want, "{q:?}");
        }
    }

    #[test]
    fn inspect_query_needs_app_and_inspect_as_the_shell_reads_them() {
        for (q, want) in [
            (Some("app=1&inspect=1"), true),
            (Some("inspect=1&x=2&app=1"), true),
            (Some("app=%31&inspect=1"), true),
            (Some("inspect=1"), false),
            (Some("app=1"), false),
            (Some("app=1&inspect=0"), false),
            (Some("app=2&app=1&inspect=1"), false),
            (None, false),
        ] {
            assert_eq!(inspect_query(q), want, "{q:?}");
        }
    }

    #[test]
    fn script_json_cannot_close_its_element_or_break_a_line() {
        let v = json!({"t": "</script><!--<script>\u{2028}\u{2029}&>"});
        let s = script_json(&v);
        for bad in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
            assert!(!s.contains(bad), "{s}");
        }
        assert_eq!(serde_json::from_str::<Value>(&s).unwrap(), v);
    }

    #[test]
    fn html_escape_covers_text_and_attributes() {
        assert_eq!(
            html_escape(r#"<a href="x" title='y'>&</a>"#),
            "&lt;a href=&quot;x&quot; title=&#39;y&#39;&gt;&amp;&lt;/a&gt;"
        );
    }

    #[test]
    fn inject_without_data_only_removes_the_markers() {
        let t = "<head><title>Clax</title><!--clax:boot--></head><div class=\"stage\"><!--clax:frame--></div><h1></h1>";
        assert_eq!(
            inject(t, None),
            "<head><title>Clax</title></head><div class=\"stage\"></div><h1></h1>"
        );
        let i = Injected {
            boot: "{\"v\":1}".into(),
            frame: Some("<iframe></iframe>".into()),
            title: "A <b>".into(),
        };
        assert_eq!(
            inject(t, Some(&i)),
            "<head><title>A &lt;b&gt; · Clax</title><script type=\"application/json\" id=\"clax-boot\">{\"v\":1}</script></head><div class=\"stage\"><iframe></iframe></div><h1>A &lt;b&gt;</h1>"
        );
    }

    #[test]
    fn a_field_joins_the_escaped_block() {
        let b = script_json(&json!({"v": 1}));
        let out = with_field(&b, "deciders", &json!({"x": "</script>"}));
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!({"v": 1, "deciders": {"x": "</script>"}})
        );
        assert!(!out.contains('<'), "{out}");
        assert_eq!(with_field("{}", "k", &json!(1)), "{\"k\":1}");
    }

    #[test]
    fn a_title_cannot_forge_a_marker() {
        let t =
            "<head><!--clax:boot--></head><div class=\"stage\"><!--clax:frame--></div><h1></h1>";
        let i = Injected {
            boot: "{}".into(),
            frame: None,
            title: "<!--clax:frame--><!--clax:boot-->".into(),
        };
        let out = inject(t, Some(&i));
        assert_eq!(out.matches("<script").count(), 1);
        assert!(out.contains("<h1>&lt;!--clax:frame--&gt;&lt;!--clax:boot--&gt;</h1>"));
    }

    #[test]
    fn the_site_names_the_domain_the_scheme_and_a_port_that_is_not_the_default() {
        let site = json!({"domain": "localhost", "scheme": "http", "port": 7481});
        assert_eq!(
            site_origin(&site, "7q3k9mzx2b4t"),
            "http://7q3k9mzx2b4t.localhost:7481"
        );
        let site = json!({"domain": "clax.run", "scheme": "https", "port": null});
        assert_eq!(
            site_origin(&site, "7q3k9mzx2b4t"),
            "https://7q3k9mzx2b4t.clax.run"
        );
        assert_eq!(host_port("localhost:7481"), ("localhost", Some("7481")));
        assert_eq!(host_port("clax.dev"), ("clax.dev", None));
        assert_eq!(host_port("[::1]:7"), ("[::1]", Some("7")));
    }
}
