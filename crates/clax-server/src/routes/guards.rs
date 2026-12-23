//! The guards on every route the router mounts (`crate::router`, read
//! from its source): live pages stay hidden from callers that may not see
//! them ([`l10`]), each handler declares its class for agents
//! ([`agents`]), and each `/api/` route names its operation and the MCP tool
//! that reaches it ([`operations`]).

#[cfg(test)]
mod operations;

/// Every route keeps live pages from callers that may not see them (spec
/// 2026-10-05-chrome-overlay-design L10). The routes are read from the
/// router's source (`crate::router`), so a new one fails here until it is
/// path-covered (an artifact ID in the path that `hide_live_pages` reads,
/// or `/api/live/…`) or its handler is listed in [`l10::GUARDS`] with the
/// guard its source shows.
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod l10 {
    /// How a handler of a route outside the path rule keeps live pages hidden.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Guard {
        /// It takes `RequireToken`: the token sees live pages, and an agent
        /// of another machine never gets past it.
        Token,
        /// It takes `Agent<…>` or `TokenOrAgent<…>`, and reaches an artifact
        /// only through the extractor: `.artifact()` (its path's `{aid}`)
        /// or `.named_artifact(…)` (one its query or body names), never
        /// parsing an ID itself. The token sees live pages; the extractor
        /// answers an agent of another machine 404 for a live page either
        /// way (`hide_live_pages` does not cover `/api/sessions/…`).
        AgentPath,
        /// It takes `Agent<…>` or `TokenOrAgent<…>` whose need keeps a
        /// person's agent off the route (`agent::ROUTES`: `grants` false,
        /// or a `Filtered` need not yet in `FILTERED_LIVE`): the token sees
        /// live pages, and no agent of another machine reaches it. A task
        /// that opens it to grants must give it another guard.
        GrantsKept,
        /// It takes `SeesLive` and checks the artifact its query or body names.
        SeesLive,
        /// A listing or stream that leaves live pages out unless
        /// `sees_live_pages`.
        Filtered,
        /// It takes `Agent<…>` or `TokenOrAgent<…>` and makes a new
        /// artifact: it names none that exists, so neither parses one from
        /// the request nor names one outside its path.
        Creates,
        /// It takes `DeniedToGrants`, refuses the owner's agents
        /// (`refuse_agents`), and makes a new artifact for a person: it
        /// names none that exists, so neither parses one from the request
        /// nor names one outside its path.
        PersonCreates,
        /// It names no artifact.
        NoArtifact,
        /// A browser route (`browser_person`) that names an artifact only to
        /// answer whether the caller created it (`creator_holds`): a live
        /// page is the owner's own, so a connected person reads the same
        /// answer for one as for an artifact that does not exist, and the
        /// owner sees live pages.
        CreatorOnly,
        /// It refuses every caller but the owner (`who.require_owner(…)`, or
        /// the audit history's narrower token-or-owner-cookie check); every
        /// owner credential sees live pages (the extension's is
        /// loopback-only).
        Owner,
        /// It serves one person's own items, the owner's or a connected
        /// person's (`recipient_of(&s, &who)`, which reads `who.person(`, or
        /// `reader_of(&s, &d, &who)`, which adds the owner's own agent),
        /// and hands that recipient to every store read and mark, never an
        /// unscoped lookup: no item about a live page is made for a person
        /// (clax-core's inbox), and a person's view names none
        /// (`clax_http::views::inbox`), so a LAN browser never learns of one.
        Person,
        /// A ClaxBot route (spec 2026-10-21-claxbot-design §10): it takes
        /// `DeniedToGrants` and admits its caller through one of the
        /// bot routes' checks (the caller's own, an admin's, a run's
        /// readers', the audit's readers), and checks a live page where it
        /// names an artifact itself (`live_ids.contains`), so only the
        /// owner reaches one.
        Bot,
    }
    use Guard::*;

    /// The handlers of the routes the path rule does not cover.
    const GUARDS: &[(&str, Guard)] = &[
        ("token::token", NoArtifact),
        ("buy_return::get", NoArtifact),
        ("login::redeem", NoArtifact),
        ("get_page::apple_app_site_association", NoArtifact),
        ("get_page::assetlinks", NoArtifact),
        ("remotes::list", Owner),
        ("remotes::add", Owner),
        ("remotes::poll", Owner),
        ("remotes::remove", Owner),
        ("remote_requests::ask", NoArtifact),
        ("remote_requests::poll", NoArtifact),
        ("remote_requests::answer", NoArtifact),
        ("remote_requests::mutes", Owner),
        ("remote_requests::unmute", NoArtifact),
        ("remote_apps::link", Owner),
        ("remote_apps::apps", Owner),
        ("remote_apps::unpublish", Owner),
        ("remote_apps::git_token", Owner),
        ("remote_apps::head", Owner),
        ("remote_apps::bundle", Owner),
        ("remote_apps::version_files", Owner),
        ("remote_artifacts::get", Owner),
        ("remote_artifacts::file", Owner),
        ("remote_artifacts::threads", Owner),
        ("remote_artifacts::thread", Owner),
        ("remote_artifacts::create_thread", Owner),
        ("remote_artifacts::comment", Owner),
        ("remote_artifacts::resolve", Owner),
        ("remote_artifacts::reopen", Owner),
        ("remote_artifacts::handoff", Owner),
        ("remote_apps::get_sharing", Owner),
        ("remote_apps::put_link", Owner),
        ("remote_apps::put_share", Owner),
        ("remote_apps::delete_share", Owner),
        ("remote_apps::put_comments", Owner),
        ("remote_apps::comment", Owner),
        ("remote_apps::record_install", Owner),
        ("settings::get", Bot),
        ("settings::put", Bot),
        ("bot_surfaces::list", NoArtifact),
        ("bot_surfaces::register", NoArtifact),
        ("bot_surfaces::start", NoArtifact),
        ("bot_surfaces::serve", NoArtifact),
        ("bot_content::upload", NoArtifact),
        ("bot_content::download", NoArtifact),
        ("bot_messages::send", NoArtifact),
        ("bot_messages::state", NoArtifact),
        ("bot_joins::put", NoArtifact),
        ("bot::me_get", Bot),
        ("bot::me_put", Bot),
        ("bot::key_put", Bot),
        ("bot::key_delete", Bot),
        ("bot::purchase_start", Bot),
        ("bot::purchase_confirm", Bot),
        ("bot::stripe_webhook", NoArtifact),
        ("bot::usage", Bot),
        ("bot::me_flags", Bot),
        ("feedback_integration::token", NoArtifact),
        ("feedback_integration::config", NoArtifact),
        ("containers::config", NoArtifact),
        ("bot::list", Bot),
        ("bot::create", Bot),
        ("bot::get", Bot),
        ("bot::cancel", Bot),
        ("bot::draft_index", Bot),
        ("bot::draft_file", Bot),
        ("bot::events", Bot),
        ("admin::people", Bot),
        ("admin::set_flags", Bot),
        ("admin::set_role", Bot),
        ("admin::set_credits", Bot),
        ("admin::provider", Bot),
        ("admin::set_provider", Bot),
        ("admin::set_key", Bot),
        ("admin::clear_key", Bot),
        ("admin::test", Bot),
        ("admin::web", Bot),
        ("admin::set_web", Bot),
        ("admin::set_web_token", Bot),
        ("admin::clear_web_token", Bot),
        ("admin::models", Bot),
        ("admin::failures", Bot),
        ("admin::pricing", Bot),
        ("admin::set_pricing", Bot),
        ("admin::price_from_tokenulator", Bot),
        ("admin::set_model_rates", Bot),
        ("admin::delete_model_rates", Bot),
        ("admin::refresh_catalog", Bot),
        ("admin::usage", Bot),
        ("audit_trail::list", Bot),
        ("audit_trail::get", Bot),
        ("artifacts::list", Filtered),
        ("tags::list", Filtered),
        ("tags::create", NoArtifact),
        ("tags::update", NoArtifact),
        ("tags::delete", NoArtifact),
        ("artifacts::create", Creates),
        ("artifacts::create_from_brief", PersonCreates),
        ("sessions::list", AgentPath),
        ("sessions::register", AgentPath),
        ("sessions::join", AgentPath),
        ("sessions::get", AgentPath),
        ("sessions::patch", AgentPath),
        ("app_drafts::create", Token),
        ("app_drafts::list", Token),
        ("app_drafts::delete", Token),
        ("app_drafts::render", Token),
        ("client_imports::import", Token),
        ("sessions::push_status", NoArtifact),
        ("sessions::tool_call_ids", NoArtifact),
        ("sample::daemon", Token),
        ("sample::put_key", Token),
        ("health::trim", Token),
        ("jobs::claim", Token),
        ("jobs::release", Token),
        ("jobs::create", Token),
        ("jobs::list", Token),
        ("jobs::get_one", Token),
        ("jobs::patch", Token),
        ("jobs::put_thread", Token),
        ("jobs::delete_thread", Token),
        ("jobs::put_question", Token),
        ("jobs::commit", Token),
        ("jobs::consents", Token),
        ("jobs::put_consent", Token),
        ("jobs::delete_consent", Token),
        ("threads::list_all", GrantsKept),
        ("working::roster", Filtered),
        ("working::for_session", AgentPath),
        ("working::renew", AgentPath),
        ("working::end", AgentPath),
        ("working::put", AgentPath),
        ("working::delete", AgentPath),
        ("drafts::put", AgentPath),
        ("drafts::delete", AgentPath),
        ("git_token::session_mint", AgentPath),
        ("working::skew", Token),
        ("viewers::lookup", NoArtifact),
        ("viewers::me", NoArtifact),
        ("viewers::set_me", NoArtifact),
        ("viewers::seen", SeesLive),
        ("viewers::set_seen", SeesLive),
        ("viewers::attention", SeesLive),
        ("viewers::set_looked", SeesLive),
        ("viewers::set_presence", SeesLive),
        ("extension::status", Token),
        ("extension::mint", Token),
        ("login::create", Token),
        ("login::state", Token),
        ("login::end_all", Token),
        ("login::retire", NoArtifact),
        ("confirmations::get_one", Token),
        ("confirmations::list", Owner),
        ("confirmations::answer", NoArtifact),
        ("passkeys::list", Owner),
        ("passkeys::challenge", NoArtifact),
        ("passkeys::register", NoArtifact),
        ("passkeys::settings", NoArtifact),
        ("passkeys::remove", NoArtifact),
        ("extension::revoke", Token),
        ("stream::open", Filtered),
        ("stream::open_socket", Filtered),
        ("stream::update", SeesLive),
        ("stream::open_streams", Token),
        ("events::events", Filtered),
        ("events::open_streams", Token),
        ("watches::list", AgentPath),
        ("watches::put", AgentPath),
        ("watches::delete", AgentPath),
        ("watches::live_put", Token),
        ("watches::live_delete", Token),
        ("watches::remote_put", Owner),
        ("watches::remote_delete", Owner),
        ("feedback::ack", AgentPath),
        ("toolpath::session_tool_call", AgentPath),
        ("toolpath::tool_call", Token),
        ("feedback::poll", AgentPath),
        ("feedback::notices", AgentPath),
        ("surface::where_to_ask", AgentPath),
        ("surface::terminal", AgentPath),
        ("questions::create", AgentPath),
        ("questions::poll", AgentPath),
        ("questions::withdraw", AgentPath),
        ("questions::release", AgentPath),
        ("questions::terminal", AgentPath),
        ("questions::waiters", Token),
        ("feedback::waiters", Token),
        ("questions::expire", Token),
        ("feedback::expire", Token),
        ("feedback::hold", Token),
        ("approvals::ask", AgentPath),
        ("threads::handoff", AgentPath),
        ("approvals::poll", AgentPath),
        ("approvals::list", NoArtifact),
        ("approvals::requests", NoArtifact),
        ("approvals::create", NoArtifact),
        ("approvals::revoke", NoArtifact),
        ("approvals::decide", NoArtifact),
        ("questions::list", Person),
        ("questions::get_one", Person),
        ("questions::answer", Person),
        ("questions::decline", Person),
        ("questions::release_owner", Person),
        ("questions::pull", Person),
        ("inbox::list", Person),
        ("inbox::summary", Person),
        ("inbox::read_many", Person),
        ("inbox::get_one", Person),
        ("inbox::read_one", Person),
        ("inbox::unread_one", Person),
        ("shell::gallery_page", NoArtifact),
        ("shell::static_file", NoArtifact),
        ("shell::service_worker", NoArtifact),
        ("web_push::status", Owner),
        ("web_push::subscribe", Owner),
        ("web_push::unsubscribe", Owner),
        ("sign::page", Owner),
        ("sign::pending", Owner),
        ("sign::queue", Owner),
        ("health::healthz", NoArtifact),
        ("assets::blob", SeesLive),
        ("site_signin::page", SeesLive),
        ("assets::scoped_blob", SeesLive),
        ("perf::calibrate", Token),
        ("perf::verify_times", Token),
        ("toolpath::export", Bot),
        ("toolpath::status", Owner),
        ("grants::list", Owner),
        ("grants::request", NoArtifact),
        // Report queues (spec 2026-10-27-clax-sdk-design §7): each names
        // no artifact in its path; a report's artifact is the queue's.
        ("queues::list", NoArtifact),
        ("queues::create", NoArtifact),
        ("queues::patch", NoArtifact),
        ("queues::delete", NoArtifact),
        ("queues::members", NoArtifact),
        ("queues::responders", NoArtifact),
        ("queues::put_responders", NoArtifact),
        ("queues::redeem_responders", NoArtifact),
        ("queues::people", NoArtifact),
        ("queues::policy", NoArtifact),
        ("queues::set_policy", NoArtifact),
        ("queues::put_member", NoArtifact),
        ("queues::delete_member", NoArtifact),
        ("queues::add_member", NoArtifact),
        ("queues::delete_invite", NoArtifact),
        ("queues::grants", NoArtifact),
        ("queues::create_grant", NoArtifact),
        ("queues::revoke_grant", NoArtifact),
        ("installs::list", NoArtifact),
        ("installs::create", NoArtifact),
        ("installs::patch", NoArtifact),
        ("installs::delete", NoArtifact),
        ("queue_requests::ask", NoArtifact),
        ("queue_requests::get", NoArtifact),
        ("queue_requests::take", NoArtifact),
        ("queue_requests::list", NoArtifact),
        ("queue_requests::approve", NoArtifact),
        ("queue_requests::deny", NoArtifact),
        ("page_reporter::token", NoArtifact),
        ("queue_agent::list", NoArtifact),
        ("queue_agent::file", NoArtifact),
        ("queue_agent::watch", NoArtifact),
        ("queue_agent::unwatch", NoArtifact),
        ("queue_agent::get", NoArtifact),
        ("queue_agent::patch", NoArtifact),
        ("queue_agent::claim", NoArtifact),
        ("queue_agent::renew", NoArtifact),
        ("queue_agent::release", NoArtifact),
        ("queue_agent::reply", NoArtifact),
        ("queue_agent::resolve", NoArtifact),
        ("queue_agent::patch_artifact", NoArtifact),
        ("queue_agent::clip", NoArtifact),
        ("queue_agent::fix", NoArtifact),
        ("queue_agent::verify", NoArtifact),
        ("queue_agent::reopen", NoArtifact),
        ("queue_agent::diagnostics", NoArtifact),
        ("queue_agent::comment_clip", NoArtifact),
        ("discovery::get", NoArtifact),
        ("grants::revoke", NoArtifact),
        ("grants::poll", NoArtifact),
        ("grants::disconnect", NoArtifact),
        ("grants::revoke_token", NoArtifact),
        ("grants::approve", NoArtifact),
        ("grants::deny", NoArtifact),
        ("grants::list_invites", Owner),
        ("grants::create_invite", NoArtifact),
        ("grants::revoke_invite", NoArtifact),
        ("grants::test_sweep", Token),
        ("login::test_viewer", Token),
        ("grants::test_index", Token),
        ("grants::test_fail_index", Token),
        ("connect::browser_link", NoArtifact),
        ("people::rename_agent", NoArtifact),
        ("people::end_agent", NoArtifact),
        ("people::narrow_agent", NoArtifact),
        ("people::elevate_agent", NoArtifact),
        ("people::unelevate_agent", NoArtifact),
        ("people::list_people", NoArtifact),
        ("people::me", NoArtifact),
        ("people::raises", CreatorOnly),
        ("people::narrow_grant", NoArtifact),
        ("people::revoke_person", NoArtifact),
        ("people::reinstate_person", NoArtifact),
        ("people::set_rights", NoArtifact),
        ("people::list_agents", Filtered),
        // Reads no artifact: a local answer is the URL's own ID, unlooked-up,
        // and the pushed links it reads are the owner's and owner agents' alone.
        ("resolve::get", NoArtifact),
        ("agent::test_gate", Token),
        ("agent::test_caller", NoArtifact),
    ];

    /// Routes whose handler is not a module function, and why they are safe.
    const INLINE: &[(&str, &str)] = &[
        (
            "/api/_test/sleep/{ms}",
            "debug builds only; RequireToken; names no artifact",
        ),
        (
            "/api/_test/slow_publish/{ms}",
            "debug builds only; RequireToken; makes an HTML artifact",
        ),
        (
            "/api/_test/audit/ctx",
            "debug builds only, the testkit's daemon only; names no artifact",
        ),
        ("/api/admin/shutdown", "RequireToken"),
    ];

    pub(super) fn module_source(m: &str) -> &'static str {
        module_source_opt(m).unwrap_or_else(|| panic!("no route module {m}"))
    }

    pub(super) fn module_source_opt(m: &str) -> Option<&'static str> {
        Some(match m {
            "admin" => include_str!("admin.rs"),
            "analytics" => include_str!("analytics.rs"),
            "app_bundles" => include_str!("app_bundles.rs"),
            "app_drafts" => include_str!("app_drafts.rs"),
            "client_imports" => include_str!("client_imports.rs"),
            "approvals" => include_str!("approvals.rs"),
            "audit_trail" => include_str!("audit_trail.rs"),
            "bot" => include_str!("bot.rs"),
            "bot_surfaces" => include_str!("bot_surfaces.rs"),
            "bot_content" => include_str!("bot_content.rs"),
            "bot_messages" => include_str!("bot_messages.rs"),
            "bot_joins" => include_str!("bot_joins.rs"),
            "artifacts" => include_str!("artifacts.rs"),
            "assets" => include_str!("assets.rs"),
            "connect" => include_str!("connect.rs"),
            "grants" => include_str!("grants.rs"),
            "containers" => include_str!("containers.rs"),
            "content" => include_str!("content.rs"),
            "docs" => include_str!("docs.rs"),
            "drafts" => include_str!("drafts.rs"),
            "events" => include_str!("events.rs"),
            "extension" => include_str!("extension.rs"),
            "feedback" => include_str!("feedback.rs"),
            "git_token" => include_str!("git_token.rs"),
            "health" => include_str!("health.rs"),
            "inbox" => include_str!("inbox.rs"),
            "jobs" => include_str!("jobs.rs"),
            "live" => include_str!("live.rs"),
            "net" => include_str!("net.rs"),
            "perf" => include_str!("perf.rs"),
            "questions" => include_str!("questions.rs"),
            "remotes" => include_str!("remotes.rs"),
            "remote_requests" => include_str!("remote_requests.rs"),
            "resolve" => include_str!("resolve.rs"),
            "remote_apps" => include_str!("remote_apps.rs"),
            "remote_artifacts" => include_str!("remote_artifacts.rs"),
            "room" => include_str!("room.rs"),
            "live_layers" => include_str!("live_layers.rs"),
            "buy_return" => include_str!("buy_return.rs"),
            "login" => include_str!("login.rs"),
            "confirmations" => include_str!("confirmations.rs"),
            "passkeys" => include_str!("passkeys.rs"),
            "sample" => include_str!("sample.rs"),
            "sessions" => include_str!("sessions.rs"),
            "settings" => include_str!("settings.rs"),
            "shell" => include_str!("../shell/mod.rs"),
            "get_page" => include_str!("../shell/get_page.rs"),
            "sites" => include_str!("sites.rs"),
            "site_signin" => include_str!("site_signin.rs"),
            "snapshot" => include_str!("snapshot.rs"),
            "stream" => include_str!("stream.rs"),
            "surface" => include_str!("surface.rs"),
            "threads" => include_str!("threads.rs"),
            "token" => include_str!("token.rs"),
            "toolpath" => include_str!("toolpath.rs"),
            "viewers" => include_str!("viewers.rs"),
            "watches" => include_str!("watches.rs"),
            "web_push" => include_str!("web_push.rs"),
            "sign" => include_str!("sign.rs"),
            "working" => include_str!("working.rs"),
            "tags" => include_str!("tags.rs"),
            "queues" => include_str!("queues.rs"),
            "installs" => include_str!("installs.rs"),
            "queue_requests" => include_str!("queue_requests.rs"),
            "queue_agent" => include_str!("queue_agent.rs"),
            "page_reporter" => include_str!("page_reporter.rs"),
            "discovery" => include_str!("discovery.rs"),
            "agent" => include_str!("../../../clax-http/src/agent.rs"),
            "mcp" => include_str!("mcp.rs"),
            "people" => include_str!("people.rs"),
            "permissions" => include_str!("permissions.rs"),
            "feedback_integration" => include_str!("../integrations/feedback.rs"),
            _ => return None,
        })
    }

    /// Each `.route("<path>", <handlers>)` of `src`: the path and the
    /// handlers' text.
    pub(super) fn routes(src: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut rest = src;
        while let Some(i) = rest.find(".route(") {
            let after = &rest[i + ".route(".len()..];
            let mut depth = 1;
            let mut end = 0;
            for (j, c) in after.char_indices() {
                match c {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = j;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let call = &after[..end];
            let open = call.find('"').expect("a path literal");
            let close = open + 1 + call[open + 1..].find('"').unwrap();
            out.push((
                call[open + 1..close].to_string(),
                call[close + 1..].to_string(),
            ));
            rest = &after[end..];
        }
        out
    }

    /// The `module::function` handlers named in `text`.
    pub(super) fn handlers(text: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let b = text.as_bytes();
        let ident = |c: u8| c.is_ascii_lowercase() || c == b'_';
        let mut i = 0;
        while let Some(k) = text[i..].find("::") {
            let at = i + k;
            let mut s = at;
            while s > 0 && ident(b[s - 1]) {
                s -= 1;
            }
            let mut e = at + 2;
            while e < b.len() && ident(b[e]) {
                e += 1;
            }
            let (m, f) = (&text[s..at], &text[at + 2..e]);
            if !m.is_empty()
                && !f.is_empty()
                && !["axum", "routing", "crate", "clax_http"].contains(&m)
            {
                out.push((m.to_string(), f.to_string()));
            }
            i = at + 2;
        }
        out
    }

    /// The text of `pub async fn name` in `src`: its signature and body.
    pub(super) fn function<'a>(src: &'a str, name: &str) -> &'a str {
        let start = src
            .find(&format!("pub async fn {name}("))
            .unwrap_or_else(|| panic!("no handler {name}"));
        let rest = &src[start..];
        let end = rest.find("\n}\n").map_or(rest.len(), |e| e + 3);
        &rest[..end]
    }

    /// Resolving an [`AuditCtx`](clax_core::audit::AuditCtx) makes the
    /// owner's or a first-time viewer's row when it is missing, so only
    /// handlers that record events take it (or a
    /// [`DeferredAudit`](clax_http::audit::DeferredAudit) to resolve it later),
    /// and no `GET` handler does.
    /// `X-Clax-Reader` is admitted on exactly the document read routes:
    /// every mounted path, with each `{param}` filled in, passes
    /// `reader_route` only when it is one of them, so a new route under
    /// `…/docs/` cannot take the header without being added here.
    #[test]
    fn only_the_document_reads_admit_the_reader_header() {
        let src = include_str!("../router.rs");
        let admitted = [
            "/api/artifacts/{aid}/docs",
            "/api/artifacts/{aid}/docs/{*path}",
            "/api/artifacts/{aid}/docs:collections",
        ];
        let fill = |template: &str| -> String {
            template
                .split('/')
                .map(|seg| match seg {
                    s if s.starts_with("{*") => "a/b".to_string(),
                    s if s.starts_with('{') => "7q3k9mzx2b4t".to_string(),
                    s => s.to_string(),
                })
                .collect::<Vec<_>>()
                .join("/")
        };
        let mut seen = 0;
        for (path, _) in routes(src) {
            let want = admitted.contains(&path.as_str());
            assert_eq!(
                clax_http::db_caller::reader_route(&fill(&path)),
                want,
                "{path}"
            );
            seen += usize::from(want);
        }
        assert_eq!(seen, admitted.len(), "every admitted route is mounted");
    }

    #[test]
    fn no_get_route_resolves_the_audit_context() {
        let src = include_str!("../router.rs");
        let ident = |c: char| c.is_ascii_lowercase() || c == '_' || c == ':';
        let mut checked = 0;
        for (path, text) in routes(src) {
            let mut rest = text.as_str();
            while let Some(i) = rest.find("get(") {
                let before = rest[..i].chars().next_back();
                let after = &rest[i + "get(".len()..];
                rest = after;
                if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    continue;
                }
                let name: String = after.chars().take_while(|c| ident(*c)).collect();
                let Some((m, f)) = name.trim_start_matches("crate::").split_once("::") else {
                    continue;
                };
                let sig = function(module_source(m), f);
                let sig = &sig[..sig.find('{').unwrap()];
                assert!(
                    !sig.contains("AuditCtx") && !sig.contains("DeferredAudit"),
                    "GET {path} ({name}) takes AuditCtx or DeferredAudit"
                );
                checked += 1;
            }
        }
        assert!(checked > 20, "found only {checked} GET handlers");
    }

    /// The handlers that take [`AuditCtx`](clax_core::audit::AuditCtx) and
    /// record some of their changes (the pages and snapshots they make) but
    /// not yet their main event: the kinds each still owes, and the plan task
    /// (plan 2026-10-06-toolpath-audit) that records them. Remove an entry
    /// with the change that records its kinds.
    const PARTLY_AUDITED: &[(&str, &str)] = &[];

    /// The handlers of routes that are not `GET` and take no audit context
    /// ([`AuditCtx`](clax_core::audit::AuditCtx) or
    /// [`DeferredAudit`](clax_http::audit::DeferredAudit)), and why.
    const UNAUDITED: &[(&str, &str)] = &[
        (
            "bot::purchase_start",
            "writes an order and makes a checkout at the payment provider; nothing is granted until it is paid, recorded as credits.purchase",
        ),
        (
            "bot::stripe_webhook",
            "the payment provider's signed event, of no caller: the purchase is recorded as credits.purchase by system:daemon",
        ),
        (
            "bot_surfaces::serve",
            "a host's long-poll: each answer it brings is journaled as its run's call",
        ),
        (
            "bot_content::upload",
            "a host's bytes for its run, kept with the run's journal: the answer that names them is journaled as the run's call",
        ),
        (
            "bot_messages::send",
            "a host's message to its run, kept in the run's inbox and in the payload of the turn that is given it",
        ),
        (
            "bot_joins::put",
            "a host's joins: no audit kind records them yet (crates/clax-core/src/audit/mod.rs)",
        ),
        ("working::renew", "a heartbeat (§6.11)"),
        (
            "queue_agent::renew",
            "a heartbeat on the caller's own lease (spec 2026-10-27-clax-sdk-design §7.4)",
        ),
        (
            "queue_agent::watch",
            "the caller's own session's subscription to a queue's wakes, which ends with the session; it changes no content (spec 2026-10-29-feedback-loop-design §7.3)",
        ),
        (
            "queue_agent::unwatch",
            "ends the caller's own session's subscription to a queue's wakes; it changes no content",
        ),
        (
            "site_signin::frame_load",
            "says whether a value is one of a framed page's load; changes nothing",
        ),
        (
            "site_signin::site_code",
            "mints a one-use code for the caller's own browser to read a site it may read; changes nothing",
        ),
        (
            "login::create",
            "mints a one-use login code a browser of this machine redeems at GET /login; changes no one's content",
        ),
        (
            "login::end_all",
            "ends the owner's own browser sessions; changes no one's content",
        ),
        (
            "login::retire",
            "ends the sessions the calling browser's own earlier logins opened; changes no one's content",
        ),
        (
            "passkeys::challenge",
            "hands out a one-use WebAuthn challenge; changes no one's content",
        ),
        (
            "app_bundles::record_install",
            "an anonymous count of an app's installs, of no one's content",
        ),
        (
            "admin::test",
            "a read of the provider's model list, recorded as the view view.admin {page: provider.test}; a failure is kept in the provider failure log, which is not content",
        ),
        (
            "admin::refresh_catalog",
            "replaces the cached public price catalog (as the daemon's daily refresh does, unaudited); changes no setting or cost line",
        ),
        (
            "settings::put",
            "writes the home's config.toml, not the store; its changes are recorded as admin.settings by the SettingsAudit hook (clax_http::bot::SettingsRecorded)",
        ),
        (
            "web_push::subscribe",
            "a device's push subscription, kept in the home's files, not the store",
        ),
        (
            "web_push::unsubscribe",
            "forgets a device's push subscription in the home's files",
        ),
        (
            "sign::queue",
            "queues an unsigned chitin message through the chitin CLI, not the store",
        ),
        (
            "feedback_integration::token",
            "mints a reporter token through the public reporter-tokens route, and minting is unaudited by design: that route records nothing for any backend's mint, this one's included (spec 2026-10-29-feedback-loop-design §10.2)",
        ),
        (
            "remotes::add",
            "a sign-in to a public Clax, which audits the token it mints",
        ),
        (
            "remotes::poll",
            "a sign-in to a public Clax, which audits the token it issues",
        ),
        (
            "remotes::remove",
            "forgets a public Clax's token here; its revocation there is audited there",
        ),
        (
            "remote_requests::unmute",
            "lets agents ask again to connect a Clax instance; no content changes",
        ),
        (
            "remotes::patch_link",
            "a link's sync setting; what the sync then writes is audited where it is written",
        ),
        (
            "remotes::unlink",
            "ends a link's sync; its threads stay as they are, and nothing is written there",
        ),
        (
            "remotes::retry",
            "wakes a link's sync; what it then writes is audited where it is written",
        ),
        (
            "remote_apps::put_bundle",
            "forwards a bundle to a public Clax, which audits what it stores",
        ),
        (
            "remote_apps::link",
            "a link's base for the next publish; the publishes it makes are audited where they land",
        ),
        (
            "remote_apps::unpublish",
            "deletes a public copy there, which audits it, and ends links here as unlink does",
        ),
        (
            "remote_apps::git_token",
            "asks a public Clax for a read token, which it records; nothing here changes",
        ),
        (
            "remote_apps::put_link",
            "forwards a sharing change to a public Clax, which audits it",
        ),
        (
            "remote_apps::put_share",
            "forwards a sharing change to a public Clax, which audits it",
        ),
        (
            "remote_apps::delete_share",
            "forwards a sharing change to a public Clax, which audits it",
        ),
        (
            "remote_apps::put_comments",
            "forwards a sharing change to a public Clax, which audits it",
        ),
        (
            "remote_apps::comment",
            "forwards a comment to a public Clax, which records it",
        ),
        (
            "remote_apps::record_install",
            "forwards an install count to a public Clax, which records it",
        ),
        (
            "remote_artifacts::create_thread",
            "forwards a new thread to a connected Clax, which records it",
        ),
        (
            "remote_artifacts::comment",
            "forwards a comment to a connected Clax, which records it",
        ),
        (
            "remote_artifacts::resolve",
            "forwards a resolve to a connected Clax, which records it",
        ),
        (
            "remote_artifacts::reopen",
            "forwards a reopen to a connected Clax, which records it",
        ),
        (
            "remote_artifacts::handoff",
            "forwards a handoff to a connected Clax, which records it",
        ),
        (
            "remotes::drop_unsent",
            "drops writes that never reached a public Clax; the comments stay here",
        ),
        (
            "drafts::delete",
            "an agent's work in progress, kept in memory and never published (hosted spec §16.4)",
        ),
        (
            "working::skew",
            "debug builds only; shifts the working clock (the lapses it causes are recorded by the sweep as system:ttl)",
        ),
        ("extension::mint", "an extension credential grant (§6.11)"),
        (
            "sample::put_key",
            "sets the key a host app's daemon samples with, in memory only; no history changes, and the key is never recorded",
        ),
        (
            "health::trim",
            "releases SQLite's caches and checkpoints the WAL of an embedded core; no history changes",
        ),
        (
            "app_drafts::render",
            "the app's record of a draft's render, for the render gate; what a step then publishes is recorded by its step",
        ),
        (
            "client_imports::import",
            "the app's queue state, imported once into the jobs tables; what a job publishes or replies is recorded by its step",
        ),
        (
            "jobs::claim",
            "claims a client's queue in memory only; no history changes",
        ),
        (
            "jobs::release",
            "releases a client's queue in memory only; no history changes",
        ),
        (
            "jobs::create",
            "the app's queue state, kept in the jobs tables; what a job publishes or replies is recorded by its step",
        ),
        (
            "jobs::patch",
            "the app's queue state, kept in the jobs tables; what a job publishes or replies is recorded by its step",
        ),
        (
            "jobs::put_thread",
            "the app's queue state: which comment a job answers; the thread is unchanged",
        ),
        (
            "jobs::delete_thread",
            "the app's queue state: which comment a job answers; the thread is unchanged",
        ),
        (
            "jobs::put_question",
            "the app's queue state: which question a job waits on; the question is recorded where it is asked",
        ),
        (
            "jobs::put_consent",
            "the app's remembered consent to read another app's documents for its agent, kept for the app's prompt",
        ),
        (
            "jobs::delete_consent",
            "the app's remembered consent to read another app's documents for its agent, kept for the app's prompt",
        ),
        (
            "git_token::mint",
            "a repository credential, kept in the host's token ledger; what its pushes make is recorded as versions",
        ),
        (
            "git_token::session_mint",
            "a repository credential, kept in the host's token ledger; what its pushes make is recorded as versions",
        ),
        ("extension::revoke", "an extension credential grant (§6.11)"),
        ("stream::update", "a stream subscription (§6.11)"),
        ("viewers::set_presence", "presence (§6.11)"),
        ("viewers::set_seen", "a viewer's read marks, not history"),
        ("viewers::set_looked", "a viewer's read marks, not history"),
        ("viewers::set_me", "a viewer's own name, not history"),
        (
            "sample::sample",
            "a page's model request; changes no history",
        ),
        (
            "sample::tool_result",
            "a page's model request; changes no history",
        ),
        ("net::fetch", "a page's network request; changes no history"),
        (
            "perf::calibrate",
            "the latency gate's calibration read; changes no history",
        ),
        (
            "questions::expire",
            "debug builds only; ends a question's polls, changing no history",
        ),
        (
            "feedback::expire",
            "debug builds only; ends a session's feedback polls, changing no history",
        ),
        (
            "feedback::hold",
            "debug builds only; stops a session's feedback polls after their take, changing no history",
        ),
        (
            "grants::test_fail_index",
            "debug builds only; makes the token index's next change fail",
        ),
        (
            "grants::test_sweep",
            "debug builds only; runs the daemon's grant sweep, which records its lapses as system:expiry",
        ),
        (
            "login::test_viewer",
            "debug builds only; mints a viewer for the browser tests, of no one's content",
        ),
    ];

    /// Every handler of a route that is not `GET` either resolves the audit
    /// context, during extraction or deferred (and records what it changes, or is listed in
    /// [`PARTLY_AUDITED`] with the kinds it still owes) or is listed in
    /// [`UNAUDITED`] with the reason it records nothing, so a new route that
    /// changes history cannot leave it out of the record unnoticed.
    #[test]
    fn every_change_route_resolves_the_audit_context_or_says_why_not() {
        let src = include_str!("../router.rs");
        let ident = |c: char| c.is_ascii_lowercase() || c == '_' || c == ':';
        let mut used = std::collections::HashSet::new();
        let mut partly_used = std::collections::HashSet::new();
        let mut missing = Vec::new();
        let mut checked = 0;
        for (path, text) in routes(src) {
            for verb in ["post(", "put(", "patch(", "delete("] {
                let mut rest = text.as_str();
                while let Some(i) = rest.find(verb) {
                    let before = rest[..i].chars().next_back();
                    let after = &rest[i + verb.len()..];
                    rest = after;
                    if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                        continue;
                    }
                    let name: String = after.chars().take_while(|c| ident(*c)).collect();
                    let Some((m, f)) = name.trim_start_matches("crate::").split_once("::") else {
                        // An inline handler: INLINE says what it is.
                        continue;
                    };
                    let sig = function(module_source(m), f);
                    let sig = &sig[..sig.find('{').unwrap()];
                    let listed = UNAUDITED.iter().find(|(h, _)| *h == name);
                    let partly = PARTLY_AUDITED.iter().any(|(h, _)| *h == name);
                    if sig.contains("AuditCtx") || sig.contains("DeferredAudit") {
                        assert!(
                            listed.is_none(),
                            "{verb}{path}) ({name}) takes AuditCtx: drop it from UNAUDITED"
                        );
                        if partly {
                            partly_used.insert(name.clone());
                        }
                    } else if partly {
                        panic!(
                            "{verb}{path}) ({name}) takes no AuditCtx but PARTLY_AUDITED lists it"
                        );
                    } else if listed.is_some() {
                        used.insert(name.clone());
                    } else {
                        missing.push(format!("{verb}{path}) ({name})"));
                    }
                    checked += 1;
                }
            }
        }
        assert!(
            missing.is_empty(),
            "these take no AuditCtx: take it, or list them in UNAUDITED with the reason:\n{}",
            missing.join("\n")
        );
        assert!(checked > 30, "found only {checked} handlers");
        for (h, _) in UNAUDITED {
            assert!(
                used.contains(*h),
                "UNAUDITED lists {h}, which is no such handler"
            );
        }
        for (h, _) in PARTLY_AUDITED {
            assert!(
                partly_used.contains(*h),
                "PARTLY_AUDITED lists {h}, which is no such handler"
            );
        }
    }

    /// Each `method(module::function` of a route's handlers' text.
    pub(super) fn method_handlers(text: &str) -> Vec<(String, String, String)> {
        let mut out = Vec::new();
        let b = text.as_bytes();
        for m in ["get", "post", "put", "patch", "delete"] {
            let pat = format!("{m}(");
            let mut i = 0;
            while let Some(k) = text[i..].find(&pat) {
                let at = i + k;
                i = at + pat.len();
                if at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
                    continue;
                }
                let rest = &text[i..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_lowercase() || c == '_' || c == ':'))
                    .unwrap_or(rest.len());
                if let Some((module, f)) = rest[..end].split_once("::")
                    && !module.is_empty()
                    && !f.is_empty()
                    && !f.contains(':')
                {
                    out.push((m.to_uppercase(), module.to_string(), f.to_string()));
                }
            }
        }
        out
    }

    /// The declared need of the handler `m::f` routed at `path` in `text`.
    pub(super) fn need_of_handler(
        path: &str,
        text: &str,
        m: &str,
        f: &str,
    ) -> Option<clax_http::agent::NeedInfo> {
        method_handlers(text)
            .into_iter()
            .find(|(_, hm, hf)| hm == m && hf == f)
            .and_then(|(method, _, _)| clax_http::agent::need_of(&method.parse().unwrap(), path))
    }

    /// The need an `Agent<…>` or `TokenOrAgent<…>` in `sig` names.
    fn agent_need(sig: &str) -> Option<String> {
        let at = sig.find("Agent<")? + "Agent<".len();
        let rest = &sig[at..];
        let name = &rest[..rest.find('>')?];
        Some(name.rsplit("::").next().unwrap().to_string())
    }

    /// Every route an agent of another machine reaches is declared in
    /// `agent::ROUTES` under the need its handler takes, and every
    /// declaration is a route's: `verify_layer` finds a route's need by
    /// method and path, and a handler without `Agent<…>` is never in it.
    #[test]
    fn every_agent_route_is_declared_for_its_handler() {
        let src = include_str!("../router.rs");
        let mut seen = std::collections::HashSet::new();
        for (path, text) in routes(src) {
            for (method, m, f) in method_handlers(&text) {
                if module_source_opt(&m).is_none() {
                    continue;
                }
                let fsrc = function(module_source(&m), &f);
                let sig = &fsrc[..fsrc.find('{').unwrap()];
                let declared = clax_http::agent::ROUTES
                    .iter()
                    .find(|(rm, rp, _)| *rm == method && *rp == path);
                match (agent_need(sig), declared) {
                    (Some(n), Some((_, _, info))) => {
                        assert_eq!(info.name, n, "{method} {path}: {m}::{f} takes Agent<{n}>");
                        seen.insert((method.clone(), path.clone()));
                    }
                    (Some(n), None) => panic!(
                        "{method} {path}: {m}::{f} takes Agent<{n}> but agent::ROUTES lacks it"
                    ),
                    (None, Some(_)) => panic!(
                        "agent::ROUTES declares {method} {path}, whose handler {m}::{f} takes no Agent"
                    ),
                    (None, None) => {}
                }
            }
        }
        for (m, p, _) in clax_http::agent::ROUTES {
            assert!(
                seen.contains(&(m.to_string(), p.to_string())),
                "agent::ROUTES declares {m} {p}, which no handler serves"
            );
        }
    }

    /// `Agent` finds the session a route's path names by the parameter
    /// `{id}` under `/api/sessions/` (`agent::names_a_session`): a route
    /// that named it otherwise would skip the session check.
    #[test]
    fn every_session_route_names_its_session_id() {
        let src = include_str!("../router.rs");
        for (path, _) in routes(src) {
            for prefix in ["/api/sessions/{", "/api/_test/sessions/{"] {
                if let Some(rest) = path.strip_prefix(prefix) {
                    assert!(
                        rest.starts_with("id}"),
                        "{path} names its session otherwise than {{id}}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_route_keeps_live_pages_hidden() {
        let aid = "7q3k9mzx2b4t";
        let mut used = std::collections::HashSet::new();
        let mut inline_used = std::collections::HashSet::new();
        let src = include_str!("../router.rs");
        for (path, text) in routes(src) {
            let concrete = path.replace("{aid}", aid);
            if clax_http::live_access::live_route(&concrete)
                || clax_http::live_access::artifact_in(&concrete).as_deref() == Some(aid)
            {
                continue;
            }
            let hs = handlers(&text);
            if hs.is_empty() {
                assert!(
                    INLINE.iter().any(|(p, _)| *p == path),
                    "{path}: an inline handler outside the path rule; list it in INLINE"
                );
                inline_used.insert(path.clone());
                continue;
            }
            for (m, f) in hs {
                let name = format!("{m}::{f}");
                let guard = GUARDS
                    .iter()
                    .find(|(h, _)| *h == name)
                    .map(|(_, g)| *g)
                    .unwrap_or_else(|| {
                        panic!("{path} ({name}) is outside the path rule: list its guard in GUARDS")
                    });
                let src = function(module_source(&m), &f);
                let sig = &src[..src.find('{').unwrap()];
                match guard {
                    Token => assert!(sig.contains("RequireToken"), "{name} takes no RequireToken"),
                    AgentPath => {
                        assert!(sig.contains("Agent<"), "{name} takes no Agent");
                        for parse in ["parse_id(", "ArtifactId::parse(", "ArtifactId::new("] {
                            assert!(
                                !src.contains(parse),
                                "{name} parses an artifact ID itself ({parse}): reach it through \
                                 the extractor's .artifact() or .named_artifact()"
                            );
                        }
                        let agent = include_str!("../../../clax-http/src/agent.rs");
                        let extractor = function(agent, "named_artifact");
                        assert!(
                            agent.contains("s.live_ids.contains(a.as_str())")
                                && extractor.contains("s.live_ids.contains(id.as_str())"),
                            "Agent no longer hides live pages"
                        );
                    }
                    GrantsKept => {
                        let need = need_of_handler(&path, &text, &m, &f)
                            .unwrap_or_else(|| panic!("{name} takes no declared Agent"));
                        assert!(
                            !need.grants
                                || (need.class == clax_http::agent::Class::Filtered
                                    && !clax_http::agent::FILTERED_LIVE.contains(&need.name)),
                            "{name} is open to a person's agent: give it another guard"
                        );
                    }
                    Creates => {
                        assert!(sig.contains("Agent<"), "{name} takes no Agent");
                        for named in ["parse_id(", "named_artifact(", ".artifact()"] {
                            assert!(!src.contains(named), "{name} names an artifact ({named})");
                        }
                    }
                    PersonCreates => {
                        assert!(
                            sig.contains("DeniedToGrants") && src.contains(".refuse_agents()?"),
                            "{name} does not refuse agents"
                        );
                        for named in ["parse_id(", "named_artifact(", ".artifact()"] {
                            assert!(!src.contains(named), "{name} names an artifact ({named})");
                        }
                    }
                    SeesLive => {
                        // The check may sit in the module's `serve_blob`,
                        // which the handler hands its `SeesLive` to (the
                        // site routes share it).
                        let module = module_source(&m);
                        let helper = module.find("pub(crate) async fn serve_blob(").map(|i| {
                            let rest = &module[i..];
                            &rest[..rest.find("\n}\n").map_or(rest.len(), |e| e + 3)]
                        });
                        let checks = src.contains(".check(")
                            || (src.contains("serve_blob(")
                                && helper.is_some_and(|h| h.contains("sees.check(")));
                        assert!(
                            sig.contains("SeesLive") && checks,
                            "{name} does not check SeesLive"
                        );
                    }
                    Filtered => assert!(
                        src.contains("sees_live_pages"),
                        "{name} does not filter by sees_live_pages"
                    ),
                    Bot => {
                        assert!(
                            sig.contains("DeniedToGrants")
                                && [
                                    "admin(&s, &d).await?",
                                    "me(&s, &d).await?",
                                    "run_caller(&s, &d).await?",
                                    "reader(&s, &d).await?",
                                    "admitted(&s, &caller).await?",
                                    "may_use(&caller)?",
                                    "admin_reads_history(&s, &d, &who).await?",
                                    "serve_draft(s, d,",
                                ]
                                .iter()
                                .any(|c| src.contains(c)),
                            "{name} does not admit its caller through a ClaxBot check"
                        );
                        if [
                            "ArtifactId::parse(&q.",
                            "ArtifactId::parse(&b.",
                            "selection.artifacts",
                        ]
                        .iter()
                        .any(|n| src.contains(n))
                        {
                            assert!(
                                src.contains("live_ids.contains"),
                                "{name} names an artifact without checking for a live page"
                            );
                        }
                    }
                    Owner => assert!(
                        sig.contains("who: Identity")
                            && (src.contains("who.require_owner(")
                                || src.split_once('{').is_some_and(|(_, body)| body
                                    .trim_start()
                                    .starts_with("owner_reads_history(&who)?;"))),
                        "{name} does not refuse callers other than the owner"
                    ),
                    NoArtifact => assert!(
                        !src.contains("ArtifactId") && !src.contains("parse_id"),
                        "{name} names an artifact"
                    ),
                    CreatorOnly => assert!(
                        src.contains("browser_person(&caller")
                            && src.contains("creator_holds(")
                            && !src.contains("get_artifact("),
                        "{name} reads more of an artifact than whether its caller created it"
                    ),
                    Person => {
                        assert!(
                            sig.contains("who: Identity")
                                && (src.contains("let me = recipient_of(&s, &who).await?;")
                                    || src.contains("let by = reader_of(&s, &d, &who).await?;"))
                                && !src.contains("require_owner("),
                            "{name} does not scope itself to the caller's person"
                        );
                        // Every read and mark is the recipient's.
                        for unscoped in [
                            "db.question(",
                            "inbox_unread(None",
                            ", None)?",
                            "list_questions(None",
                        ] {
                            assert!(
                                !src.contains(unscoped),
                                "{name} reads past the caller's person ({unscoped})"
                            );
                        }
                        assert!(
                            !src.contains("InboxQuery {") || src.contains("recipient: me"),
                            "{name} builds a query of no one's inbox"
                        );
                        let inbox = include_str!("../../../clax-http/src/views/inbox.rs");
                        assert!(
                            function(inbox, "recipient_of").contains("who.person(st)"),
                            "recipient_of no longer reads who.person"
                        );
                    }
                }
                used.insert(name);
            }
        }
        for (h, _) in GUARDS {
            assert!(used.contains(*h), "GUARDS lists {h}, which no route uses");
        }
        for (p, _) in INLINE {
            assert!(
                inline_used.contains(*p),
                "INLINE lists {p}, which is not a route"
            );
        }
        // The joined sites' routes (spec §7.2) are owner-only live routes:
        // hidden from the LAN by the path rule.
        for p in [
            "/api/live/sites",
            "/api/live/sites/suggest",
            "/api/live/sites/join",
            "/api/live/sites/split",
            "/api/live/sites/answer",
        ] {
            assert!(clax_http::live_access::live_route(p), "{p}");
            assert!(routes(src).iter().any(|(r, _)| r == p), "{p} is not routed");
        }
        // `/mcp` is a `route_service` behind the token.
        let mcp = include_str!("mcp.rs");
        assert!(mcp.contains(".route_service(\"/mcp\"") && mcp.contains("require_token"));
        assert_eq!(routes(mcp).len(), 0, "a new MCP route: check it here");
        // So is the JSON-RPC adapter's, behind its own gate: the token, or
        // an agent token (`McpCaller`).
        let adapter = include_str!("mcp_http.rs");
        assert!(adapter.contains(".route_service(PATH") && adapter.contains("require_token"));
        assert_eq!(routes(adapter).len(), 0, "a new MCP route: check it here");
        let gate = |src: &'static str| {
            let at = &src[src.find("async fn require_token(").unwrap()..];
            &at[..at.find("\n}\n").unwrap()]
        };
        assert!(gate(mcp).contains("DeniedToGrants") && gate(mcp).contains("RequireToken"));
        assert!(gate(adapter).contains("caller: McpCaller"));
        // Its extractor takes an agent token only as `verify_layer`
        // verified it (a hosted daemon's bearer grant), and anything else
        // only with the token, as `/mcp`.
        let caller = super::agents::mcp_caller();
        assert!(
            caller.contains("is_bearer_grant_request")
                && caller.contains(".get::<clax_http::agent::BearerGrant>()")
                && caller.contains("RequireToken::from_request_parts(parts, state).await?;"),
            "{caller}"
        );
    }
}

/// Every route's class for agents (spec §7.5, §8.6, M7, M8): each handler
/// declares it in its signature, as `Agent<N>` (with `N`'s `need!`),
/// `DeniedToGrants` or `GrantFlow`; the declarations match the spec's route
/// table; no handler reads credentials itself; every Denied handler that
/// builds a view of others' content or streams events refuses the owner's
/// agents; and every plugin runs `clax` through its wrapper.
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod agents {
    use super::l10::{
        function, handlers, method_handlers, module_source, module_source_opt, routes,
    };
    use clax_core::rights::RightType;
    use clax_http::agent::Class;

    /// The route table of spec §7.5 for the routes an agent reaches, copied
    /// here as data: method, path, class, right (type and action).
    /// A row of the table: method, path, class, right.
    type Row = (
        &'static str,
        &'static str,
        Class,
        Option<(RightType, &'static str)>,
    );

    const EXPECTED: &[Row] = {
        use Class::*;
        use RightType::*;
        &[
            ("GET", "/api/artifacts", Filtered, Some((Artifacts, "read"))),
            (
                "POST",
                "/api/artifacts",
                Filtered,
                Some((Artifacts, "create")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "PATCH",
                "/api/artifacts/{aid}",
                Filtered,
                Some((Artifacts, "update")),
            ),
            (
                "DELETE",
                "/api/artifacts/{aid}",
                Own,
                Some((Artifacts, "delete")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/versions",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/versions/{n}",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/versions",
                Filtered,
                Some((Artifacts, "update")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/fork",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/files",
                Filtered,
                Some((Artifacts, "read")),
            ),
            // An app's head, bundles and installs (spec
            // 2026-10-21-app-push-pull §5.7, §5.9).
            (
                "GET",
                "/api/artifacts/{aid}/head",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/versions/{n}/bundle",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "PUT",
                "/api/artifacts/{aid}/versions/{n}/bundle",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/installs",
                Own,
                Some((Artifacts, "read")),
            ),
            ("GET", "/api/tags", Own, Some((Artifacts, "read"))),
            ("POST", "/api/tags", Own, Some((Artifacts, "update"))),
            (
                "PATCH",
                "/api/tags/{tag_id}",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "DELETE",
                "/api/tags/{tag_id}",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "PUT",
                "/api/artifacts/{aid}/tags",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "PATCH",
                "/api/artifacts/{aid}/tags",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/versions/{n}/files/{*path}",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/assets",
                Filtered,
                Some((Artifacts, "read")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/assets",
                Filtered,
                Some((Artifacts, "update")),
            ),
            (
                "DELETE",
                "/api/artifacts/{aid}/assets/{asset_id}",
                Own,
                Some((Artifacts, "delete")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/presence",
                Own,
                Some((Artifacts, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/working",
                Filtered,
                Some((Comments, "watch")),
            ),
            ("GET", "/api/working", Filtered, Some((Comments, "watch"))),
            ("GET", "/api/threads", Filtered, Some((Comments, "read"))),
            (
                "GET",
                "/api/artifacts/{aid}/threads",
                Filtered,
                Some((Comments, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/threads/{tid}",
                Filtered,
                Some((Comments, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/threads/{tid}/annotation",
                Filtered,
                Some((Comments, "read")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/threads/{tid}/clip",
                Filtered,
                Some((Comments, "read")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/threads",
                Filtered,
                Some((Comments, "write")),
            ),
            // An agent reply needs `reply`; any other comment also `write`.
            (
                "POST",
                "/api/artifacts/{aid}/threads/{tid}/comments",
                Filtered,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/threads/{tid}/resolve",
                Filtered,
                Some((Comments, "resolve")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/threads/{tid}/reopen",
                Filtered,
                Some((Comments, "resolve")),
            ),
            (
                "DELETE",
                "/api/artifacts/{aid}/threads/{tid}",
                Own,
                Some((Comments, "resolve")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/threads/{tid}/send",
                Filtered,
                Some((Comments, "send")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/threads:send",
                Filtered,
                Some((Comments, "send")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/docs/{*path}",
                Filtered,
                Some((Db, "read")),
            ),
            (
                "PUT",
                "/api/artifacts/{aid}/docs/{*path}",
                Filtered,
                Some((Db, "write")),
            ),
            (
                "PATCH",
                "/api/artifacts/{aid}/docs/{*path}",
                Filtered,
                Some((Db, "write")),
            ),
            (
                "DELETE",
                "/api/artifacts/{aid}/docs/{*path}",
                Filtered,
                Some((Db, "write")),
            ),
            (
                "GET",
                "/api/artifacts/{aid}/docs",
                Filtered,
                Some((Db, "read")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/docs:batch",
                Filtered,
                Some((Db, "write")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/docs:str_replace",
                Filtered,
                Some((Db, "write")),
            ),
            (
                "POST",
                "/api/artifacts/{aid}/docs:acquire",
                Filtered,
                Some((Db, "write")),
            ),
            ("POST", "/api/sessions", Own, None),
            ("POST", "/api/sessions/join", Own, None),
            ("GET", "/api/sessions", Own, None),
            ("GET", "/api/sessions/{id}", Own, None),
            ("PATCH", "/api/sessions/{id}", Own, None),
            (
                "GET",
                "/api/sessions/{id}/watches",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "PUT",
                "/api/sessions/{id}/watches/{aid}",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "DELETE",
                "/api/sessions/{id}/watches/{aid}",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "GET",
                "/api/sessions/{id}/feedback",
                Filtered,
                Some((Comments, "watch")),
            ),
            (
                "GET",
                "/api/sessions/{id}/notices",
                Filtered,
                Some((Comments, "watch")),
            ),
            (
                "POST",
                "/api/sessions/{id}/feedback/ack",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "GET",
                "/api/sessions/{id}/working",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "POST",
                "/api/sessions/{id}/working/renew",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "POST",
                "/api/sessions/{id}/working/end",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "PUT",
                "/api/sessions/{id}/working/{aid}",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "DELETE",
                "/api/sessions/{id}/working/{aid}",
                Own,
                Some((Comments, "watch")),
            ),
            // Drafting needs what publishing needs (hosted spec §16.4).
            (
                "PUT",
                "/api/sessions/{id}/drafts/{aid}",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "DELETE",
                "/api/sessions/{id}/drafts/{aid}",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "POST",
                "/api/sessions/{id}/git-token/{aid}",
                Own,
                Some((Artifacts, "read")),
            ),
            (
                "POST",
                "/api/sessions/{id}/questions",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "GET",
                "/api/sessions/{id}/questions/{qid}",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "POST",
                "/api/sessions/{id}/questions/{qid}/withdraw",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "POST",
                "/api/sessions/{id}/questions/{qid}/release",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "POST",
                "/api/sessions/{id}/questions:terminal",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "GET",
                "/api/sessions/{id}/where-to-ask",
                Own,
                Some((Ask, "ask")),
            ),
            ("POST", "/api/sessions/{id}/terminal", Own, None),
            (
                "POST",
                "/api/sessions/{id}/approvals",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "GET",
                "/api/sessions/{id}/approvals/{rid}",
                Own,
                Some((Ask, "ask")),
            ),
            (
                "POST",
                "/api/sessions/{id}/threads/{tid}/handoff",
                Filtered,
                Some((Comments, "reply")),
            ),
            ("GET", "/api/approvals", Own, None),
            ("GET", "/api/approvals/requests", Own, None),
            ("GET", "/api/agents", Own, None),
            ("GET", "/api/resolve", Own, None),
            ("POST", "/api/sessions/{id}/tool-calls", Own, None),
            ("POST", "/api/sessions/{id}/tool-call-ids", Own, None),
            // Report queues (spec 2026-10-27-clax-sdk-design §7).
            ("GET", "/api/queues", Own, None),
            ("POST", "/api/queue-requests", Own, None),
            ("GET", "/api/queue-requests/{id}", Own, None),
            ("POST", "/api/queue-requests/{id}/take", Own, None),
            (
                "GET",
                "/api/queues/{qid}/reports",
                Own,
                Some((Comments, "read")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/queues/{qid}/watch",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "DELETE",
                "/api/queues/{qid}/watch",
                Own,
                Some((Comments, "watch")),
            ),
            (
                "GET",
                "/api/queues/{qid}/reports/{tid}",
                Own,
                Some((Comments, "read")),
            ),
            (
                "PATCH",
                "/api/queues/{qid}/reports/{tid}",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "GET",
                "/api/queues/{qid}/reports/{tid}/clip",
                Own,
                Some((Comments, "read")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/claim",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/renew",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/release",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/comments",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/resolve",
                Own,
                Some((Comments, "resolve")),
            ),
            (
                "PATCH",
                "/api/queues/{qid}/reports/{tid}/artifact",
                Own,
                Some((Artifacts, "update")),
            ),
            (
                "POST",
                "/api/queues/{qid}/reports/{tid}/fix",
                Own,
                Some((Comments, "reply")),
            ),
            (
                "GET",
                "/api/queues/{qid}/reports/{tid}/diagnostics",
                Own,
                Some((Comments, "read")),
            ),
            (
                "GET",
                "/api/queues/{qid}/reports/{tid}/comments/{cid}/clip",
                Own,
                Some((Comments, "read")),
            ),
        ]
    };

    /// The routes that are Filtered for the owner's agents and Denied to a
    /// person's (spec §7.5: `GET /api/threads`).
    const OWNER_AGENTS_ONLY: &[(&str, &str)] = &[("GET", "/api/threads")];

    /// The grant flow's handlers (spec §7.5 `Grant`).
    const GRANT_FLOW: &[&str] = &[
        "grants::request",
        "grants::poll",
        "grants::disconnect",
        "grants::revoke_token",
    ];

    /// What builds a thread, comment, artifact, version, document or
    /// working view in a handler's source (the `Own` rule).
    const CONTENT_VIEWS: &[&str] = &[
        "thread_view(",
        "thread_views(",
        "thread_views_as(",
        "thread_event_views(",
        "comment_view(",
        "artifact_view(",
        "with_owner(",
        "version_view(",
        "list_versions(",
        "doc_view(",
        "doc_get(",
        "doc_query(",
        "working_view(",
        "working.for_artifact(",
        "w.for_artifact(",
        "working.roster(",
        "working.all(",
    ];

    /// What else builds a view of others' content (question, inbox item,
    /// person) or streams events (the `not_for_agents` rule).
    const PEOPLE_VIEWS: &[&str] = &[
        "question_view(",
        "questions::view(",
        "inbox_view(",
        "views_for(",
        "grant_view(",
        "invite_view(",
        "person_view(",
        "agent_view(",
        "Sse::new(",
        "WebSocketUpgrade",
        "stream_response(",
    ];

    /// Denied handlers that serve the owner's own agents, acting for the
    /// owner on the owner's data (Bobby's ruling of 2026-12-21), and what
    /// in each filters what an agent may not read yet: `reader_of` with
    /// `views_for` in the inbox, the visibility filter elsewhere.
    const SERVES_OWNER_AGENTS: &[(&str, &[&str])] = &[
        ("inbox::list", &["reader_of(", ".visibility(", "views_for("]),
        (
            "inbox::summary",
            &["reader_of(", ".visibility(", "views_for("],
        ),
        (
            "inbox::get_one",
            &["reader_of(", ".visibility(", "views_for("],
        ),
        // Both hand their reader to `mark_one`, which answers its view.
        ("inbox::read_one", &["reader_of(", "mark_one("]),
        ("inbox::unread_one", &["reader_of(", "mark_one("]),
        // Answers counts alone.
        ("inbox::read_many", &["reader_of(", ".visibility("]),
        ("bot::usage", &["Visibility::for_reader(", ".sees("]),
        (
            "permissions::permissions",
            &["reads_as_agent(", "Visibility::for_reader(", ".sees("],
        ),
    ];

    /// Denied handlers the spec names as refusing the owner's agents
    /// whatever their source shows (spec §7.5).
    const MUST_REFUSE: &[&str] = &[
        "people::list_people",
        "people::me",
        "people::raises",
        "people::set_rights",
        "people::revoke_person",
        "people::reinstate_person",
        "people::narrow_grant",
        "people::narrow_agent",
        "people::elevate_agent",
        "people::unelevate_agent",
        "people::end_agent",
        "questions::list",
        "questions::get_one",
        "questions::answer",
        "questions::decline",
        "questions::release_owner",
        "questions::pull",
        "confirmations::list",
        "confirmations::answer",
        "passkeys::list",
        "passkeys::challenge",
        "passkeys::register",
        "passkeys::settings",
        "passkeys::remove",
        "live::site",
        "events::events",
        "stream::open",
        "stream::open_socket",
        "stream::update",
        "grants::list",
        "grants::list_invites",
        "grants::create_invite",
        "grants::revoke_invite",
        "assets::blob",
        "assets::scoped_blob",
        "shell::artifact_page",
        "people::rename_agent",
        "extension::mint",
    ];

    /// Routes whose handler is not a module function: each, and the text
    /// that declares its class.
    fn inline() -> Vec<(&'static str, &'static str)> {
        let src = include_str!("../router.rs");
        let mcp = include_str!("mcp.rs");
        vec![
            ("/api/admin/shutdown", {
                let at = &src[src.find("\"/api/admin/shutdown\"").unwrap()..];
                &at[..at.find("async move").unwrap()]
            }),
            ("/api/_test/sleep/{ms}", function_any(src, "test_sleep")),
            (
                "/api/_test/slow_publish/{ms}",
                function_any(src, "test_slow_publish"),
            ),
            ("/mcp", function_any(mcp, "require_token")),
            (
                "/mcp/json",
                function_any(include_str!("mcp_http.rs"), "require_token"),
            ),
        ]
    }

    /// The JSON-RPC adapter's gate's extractor ([`super::mcp_http::McpCaller`]).
    pub(super) fn mcp_caller() -> &'static str {
        let src = include_str!("mcp_http.rs");
        let at = &src[src
            .find("impl axum::extract::FromRequestParts<AppState> for McpCaller")
            .unwrap()..];
        &at[..at.find("\n}\n").unwrap()]
    }

    /// The signature (to the first `{`) of `fn name` in `src`, public or not.
    fn function_any<'a>(src: &'a str, name: &str) -> &'a str {
        let start = src
            .find(&format!("async fn {name}("))
            .unwrap_or_else(|| panic!("no fn {name}"));
        let rest = &src[start..];
        &rest[..rest.find('{').unwrap()]
    }

    /// One routed handler: method, path, `module::function`, signature and
    /// whole source.
    struct Handler {
        method: String,
        path: String,
        name: String,
        sig: &'static str,
        src: &'static str,
    }

    /// Every handler the router mounts.
    fn every_handler() -> Vec<Handler> {
        let src = include_str!("../router.rs");
        let mut out = Vec::new();
        for (path, text) in routes(src) {
            for (method, m, f) in method_handlers(&text) {
                let Some(module) = module_source_opt(&m) else {
                    continue;
                };
                let fsrc = function(module, &f);
                out.push(Handler {
                    method,
                    path: path.clone(),
                    name: format!("{m}::{f}"),
                    sig: &fsrc[..fsrc.find('{').unwrap()],
                    src: fsrc,
                });
            }
        }
        out
    }

    /// The need an `Agent<…>` or `TokenOrAgent<…>` in `sig` names.
    fn agent_need(sig: &str) -> Option<&str> {
        let at = sig.find("Agent<")? + "Agent<".len();
        let rest = &sig[at..];
        rest[..rest.find('>')?].rsplit("::").next()
    }

    fn class_count(sig: &str) -> usize {
        sig.matches("Agent<").count()
            + sig.matches("DeniedToGrants").count()
            + sig.matches("GrantFlow").count()
            + sig.matches("McpCaller").count()
    }

    #[test]
    fn every_route_is_classified_for_agents() {
        let mut used = std::collections::HashSet::new();
        let mut expected_seen = std::collections::HashSet::new();
        for h in every_handler() {
            let (method, path, name) = (&h.method, &h.path, &h.name);
            assert_eq!(
                class_count(h.sig),
                1,
                "{method} {path}: {name} must take exactly one of Agent<N>, DeniedToGrants, GrantFlow"
            );
            let expected = EXPECTED
                .iter()
                .find(|(m, p, _, _)| m == method && p == path);
            if let Some(n) = agent_need(h.sig) {
                let (_, _, class, right) =
                    expected.unwrap_or_else(|| panic!("{method} {path}: {name} takes Agent<{n}>, but spec §7.5 gives agents no such route"));
                expected_seen.insert((method.clone(), path.clone()));
                let info = clax_http::agent::need_of(&method.parse().unwrap(), path)
                    .unwrap_or_else(|| panic!("{method} {path}: agent::ROUTES lacks it"));
                assert_eq!(info.name, n, "{method} {path}: {name}");
                assert_eq!(
                    (info.class, info.right),
                    (*class, *right),
                    "{method} {path}: {name} vs spec §7.5"
                );
                assert_eq!(
                    !info.grants,
                    OWNER_AGENTS_ONLY.contains(&(method.as_str(), path.as_str())),
                    "{method} {path}: whether a person's agent may use it"
                );
                let entry = clax_http::agent::ROUTE_NEEDS
                    .iter()
                    .find(|(hn, _, _)| hn == name)
                    .unwrap_or_else(|| panic!("ROUTE_NEEDS lacks {name}"));
                assert_eq!((entry.1, entry.2), (*right, *class), "ROUTE_NEEDS {name}");
                used.insert(name.clone());
                // The feedback routes hand over what a take filtered under
                // the session's `Visibility` (clax-core's delivery guard
                // checks that every feedback item and notice is built
                // under one).
                if info.class == Class::Filtered
                    && clax_http::agent::FILTERED_LIVE.contains(&info.name)
                {
                    assert!(
                        h.src.contains("vis.filter_")
                            || [
                                "st.take_feedback_readable(",
                                "st.take_notices(",
                                "st.take_queue_notices(",
                            ]
                            .iter()
                            .any(|t| h.src.contains(t)),
                        "{name}: a Filtered route open to agents must pass its response through vis.filter_"
                    );
                }
                if info.class == Class::Own {
                    for v in CONTENT_VIEWS {
                        assert!(!h.src.contains(v), "{name} is Own but builds a view ({v})");
                    }
                    // A question's view carries its artifact's title, an
                    // author field: an agent gets it through its
                    // Visibility (`for_asker`, `Vis::filter_question`).
                    assert!(
                        !h.src.contains("question_view(")
                            || h.src.contains("for_asker(")
                            || h.src.contains("session_close("),
                        "{name} hands an agent a question view outside its Visibility"
                    );
                }
            } else {
                assert!(
                    expected.is_none(),
                    "{method} {path}: {name} takes no Agent<N>, but spec §7.5 opens it to agents"
                );
                if h.sig.contains("GrantFlow") {
                    assert!(
                        GRANT_FLOW.contains(&name.as_str()),
                        "{name} is no grant-flow route"
                    );
                } else {
                    assert!(
                        !GRANT_FLOW.contains(&name.as_str()),
                        "{name} must take GrantFlow"
                    );
                }
            }
        }
        for (m, p, _, _) in EXPECTED {
            assert!(
                expected_seen.contains(&(m.to_string(), p.to_string())),
                "spec §7.5 opens {m} {p} to agents, but no handler there takes Agent<N>"
            );
        }
        for (h, _, _) in clax_http::agent::ROUTE_NEEDS {
            assert!(
                used.contains(*h),
                "ROUTE_NEEDS lists {h}, which no route uses"
            );
        }
        for (path, text) in inline() {
            // The adapter admits agent tokens (`McpCaller`); every other
            // inline route is refused to agents.
            let class = if path == "/mcp/json" {
                "McpCaller"
            } else {
                "DeniedToGrants"
            };
            assert!(
                class_count(text) == 1 && text.contains(class),
                "{path}: its handler must take {class}"
            );
        }
    }

    #[test]
    fn every_denied_view_refuses_owner_agents() {
        let mut checked = 0;
        let mut served = 0;
        for h in every_handler() {
            if !h.sig.contains("DeniedToGrants") {
                continue;
            }
            if let Some((_, filters)) = SERVES_OWNER_AGENTS.iter().find(|(n, _)| *n == h.name) {
                assert!(
                    !MUST_REFUSE.contains(&h.name.as_str()),
                    "{} is listed as refusing agents and as serving them",
                    h.name
                );
                for f in *filters {
                    assert!(
                        h.src.contains(f),
                        "{} serves the owner's agents without {f}",
                        h.name
                    );
                }
                served += 1;
                continue;
            }
            let builds = CONTENT_VIEWS
                .iter()
                .chain(PEOPLE_VIEWS)
                .find(|v| h.src.contains(**v));
            let named = MUST_REFUSE.contains(&h.name.as_str());
            if builds.is_some() || named {
                assert!(
                    h.src.contains(".refuse_agents()?"),
                    "{}: a Denied handler that {} must call refuse_agents()? (403 not_for_agents to the owner's agents)",
                    h.name,
                    builds.map_or("the spec names".to_string(), |v| format!(
                        "builds a view ({v})"
                    ))
                );
                checked += 1;
            }
        }
        assert!(checked >= MUST_REFUSE.len(), "{checked}");
        // A handler renamed or gone leaves no stale entry.
        assert_eq!(served, SERVES_OWNER_AGENTS.len());
    }

    #[test]
    fn no_handler_reads_credentials_itself() {
        let src = include_str!("../router.rs");
        let mut modules: Vec<(String, &str)> = routes(src)
            .iter()
            .flat_map(|(_, t)| handlers(t))
            .map(|(m, _)| m)
            .filter_map(|m| module_source_opt(&m).map(|s| (m, s)))
            .collect();
        modules.push(("mod".into(), src));
        modules.push(("mcp".into(), include_str!("mcp.rs")));
        modules.push(("mcp_http".into(), include_str!("mcp_http.rs")));
        modules.push((
            "db_caller".into(),
            include_str!("../../../clax-http/src/db_caller.rs"),
        ));
        modules.dedup_by(|a, b| a.0 == b.0);
        assert!(modules.len() > 20, "{}", modules.len());
        for (m, s) in modules {
            if m == "agent" {
                continue;
            }
            assert!(!s.contains("has_token("), "{m} calls has_token: use Caller");
            assert!(
                !s.contains("AUTHORIZATION"),
                "{m} reads Authorization: use Caller"
            );
            assert!(
                !s.to_lowercase().contains("get(\"authorization\")"),
                "{m} reads Authorization: use Caller"
            );
        }
        let _ = module_source("artifacts");
    }

    /// The marker lines around the route table in `docs/contract.md`.
    const TABLE_BEGIN: &str = "<!-- route-table:begin: generated from clax_http::agent::ROUTE_NEEDS by the test the_contract_route_table_is_the_declared_one in crates/clax-server/src/routes/guards.rs; CLAX_UPDATE_GOLDEN=1 rewrites it -->";
    const TABLE_END: &str = "<!-- route-table:end -->";

    /// A body limit as the contract writes it.
    fn size(n: usize) -> String {
        if n.is_multiple_of(1 << 20) {
            format!("{} MiB", n >> 20)
        } else if n.is_multiple_of(1024) {
            format!("{} KiB", n >> 10)
        } else {
            format!("{n} bytes")
        }
    }

    /// The contract's route table (spec §7.5) as the handlers declare it:
    /// every route an agent reaches, in [`clax_http::agent::ROUTE_NEEDS`]'s
    /// order, with its class, right, body limit and whether a person's
    /// agent may use it; then every other route, with its class and
    /// whether it refuses the owner's agents (`not_for_agents`).
    fn route_table() -> String {
        let handlers = every_handler();
        let mut out = String::from(
            "| Route | Class | Right | Body limit | A person's agents |\n|---|---|---|---|---|\n",
        );
        for (name, right, class) in clax_http::agent::ROUTE_NEEDS {
            let routed: Vec<&Handler> = handlers.iter().filter(|h| h.name == *name).collect();
            assert!(
                !routed.is_empty(),
                "ROUTE_NEEDS lists {name}, which no route uses"
            );
            for h in routed {
                let info = clax_http::agent::need_of(&h.method.parse().unwrap(), &h.path)
                    .unwrap_or_else(|| panic!("{} {}: agent::ROUTES lacks it", h.method, h.path));
                assert_eq!((info.right, info.class), (*right, *class), "{name}");
                let right = match right {
                    Some((ty, action)) => format!("`{}` `{action}`", ty.as_str()),
                    None => "none".to_string(),
                };
                let class = match class {
                    Class::Filtered => "Filtered",
                    Class::Own => "Own",
                    Class::DeniedToGrants | Class::GrantFlow => {
                        panic!("{name}: an agent's route is Filtered or Own")
                    }
                };
                let grants = if info.grants {
                    "yes"
                } else {
                    "no: the owner's agents only"
                };
                out.push_str(&format!(
                    "| `{} {}` | {class} | {right} | {} | {grants} |\n",
                    h.method,
                    h.path,
                    size(info.limit)
                ));
            }
        }
        // How a Denied handler refuses the owner's agents: `not_for_agents`
        // by `refuse_agents`, else `browser_required` by a browser gate
        // (M20) that refuses every caller but a browser's.
        let refusal = |src: &str| {
            if src.contains(".refuse_agents()?") {
                Some("not_for_agents")
            } else if [
                "browser_approver(&",
                "browser_person(&",
                "owner_browser(&",
                "require_browser(&",
            ]
            .iter()
            .any(|g| src.contains(g))
            {
                Some("browser_required")
            } else {
                None
            }
        };
        let mut rest: Vec<(String, String, &str, Option<&str>)> = handlers
            .iter()
            .filter(|h| agent_need(h.sig).is_none() && !h.path.starts_with("/api/_test/"))
            .map(|h| {
                let class = if h.sig.contains("GrantFlow") {
                    "Grant"
                } else {
                    "Denied"
                };
                (h.path.clone(), h.method.clone(), class, refusal(h.src))
            })
            .collect();
        for (path, text) in inline() {
            if !path.starts_with("/api/_test/") {
                let method = if path == "/mcp" { "ANY" } else { "POST" };
                rest.push((
                    path.to_string(),
                    method.to_string(),
                    "Denied",
                    refusal(text),
                ));
            }
        }
        rest.sort();
        rest.dedup();
        out.push_str("\n| Route | Class | Refuses the owner's agents |\n|---|---|---|\n");
        for (path, method, class, refuses) in rest {
            let owner_agents = match (class, refuses) {
                ("Grant", _) => "—".to_string(),
                (_, Some(code)) => format!("yes: 403 `{code}`"),
                (_, None) => "no".to_string(),
            };
            out.push_str(&format!(
                "| `{method} {path}` | {class} | {owner_agents} |\n"
            ));
        }
        out
    }

    /// The browser-only routes (M20) say they refuse the owner's agents,
    /// with the code they refuse them with.
    #[test]
    fn browser_only_routes_say_they_refuse_the_owners_agents() {
        let table = route_table();
        for route in [
            "POST /api/approvals",
            "POST /api/approvals/requests/{rid}/decide",
            "DELETE /api/approvals/{id}",
        ] {
            let row = format!("| `{route}` | Denied | yes: 403 `browser_required` |");
            assert!(table.contains(&row), "{row} missing from:\n{table}");
        }
    }

    /// `docs/contract.md` carries the route table [`route_table`] builds,
    /// between its markers, so the contract and the declarations cannot
    /// drift; `CLAX_UPDATE_GOLDEN=1` rewrites it.
    #[test]
    fn the_contract_route_table_is_the_declared_one() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/contract.md");
        let doc = std::fs::read_to_string(&path).expect("docs/contract.md");
        let begin = doc
            .find(TABLE_BEGIN)
            .unwrap_or_else(|| panic!("docs/contract.md lacks the line {TABLE_BEGIN}"))
            + TABLE_BEGIN.len();
        let end = begin
            + doc[begin..]
                .find(TABLE_END)
                .unwrap_or_else(|| panic!("docs/contract.md lacks the line {TABLE_END}"));
        let want = format!("\n{}", route_table());
        if doc[begin..end] == want {
            return;
        }
        if std::env::var_os("CLAX_UPDATE_GOLDEN").is_some() {
            let updated = format!("{}{want}{}", &doc[..begin], &doc[end..]);
            std::fs::write(&path, updated).expect("write docs/contract.md");
            return;
        }
        let first = doc[begin..end]
            .lines()
            .zip(want.lines())
            .find(|(a, b)| a != b)
            .map_or_else(
                || "the tables differ in length".to_string(),
                |(a, b)| format!("committed: {a}\ndeclared:  {b}"),
            );
        panic!(
            "docs/contract.md's route table differs from agent::ROUTE_NEEDS and the router; run CLAX_UPDATE_GOLDEN=1 cargo test -p clax-server the_contract_route_table to rewrite it\n{first}"
        );
    }

    /// The text from `start` to the end of its line.
    fn line_at(s: &str, start: usize) -> &str {
        let end = s[start..].find('\n').map_or(s.len(), |e| start + e);
        &s[start..end]
    }

    #[test]
    fn every_plugin_invocation_goes_through_the_wrapper() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let read =
            |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        // Every copy of the wrapper is the same file.
        let wrapper = read("scripts/ensure-clax.sh");
        for p in ["claude-code", "clax", "clax-grok", "clax-antigravity", "pi"] {
            assert_eq!(
                read(&format!("plugins/{p}/scripts/ensure-clax.sh")),
                wrapper,
                "plugins/{p}/scripts/ensure-clax.sh differs from scripts/ensure-clax.sh"
            );
        }
        // `exec` exports CLAX_CHANNEL=agent but for serve, stop, doctor, init
        // and native-host.
        let exec = &wrapper[wrapper.find("    exec)\n").expect("an exec mode")..];
        let exec = &exec[..exec.find("\n        ;;\n").unwrap()];
        assert!(
            exec.contains("serve|stop|doctor|init|native-host) ;;")
                && exec.contains("*) export CLAX_CHANNEL=agent ;;"),
            "ensure-clax.sh exec must export CLAX_CHANNEL=agent for every mode but serve, stop, doctor, init and native-host"
        );
        let tool_hook = read("scripts/tool-hook.sh");
        assert!(
            tool_hook.contains("ensure-clax.sh\" exec hook"),
            "tool-hook.sh must run ensure-clax.sh exec hook"
        );
        for p in ["claude-code", "clax", "clax-antigravity"] {
            assert_eq!(
                read(&format!("plugins/{p}/scripts/tool-hook.sh")),
                tool_hook,
                "plugins/{p}/scripts/tool-hook.sh"
            );
        }
        let runs_through_wrapper = |cmd: &str| {
            cmd.contains("/scripts/ensure-clax.sh\" exec ")
                || cmd.contains("/scripts/tool-hook.sh\"")
        };
        // Claude Code's slash commands: every `!` line.
        let mut lines = 0;
        for e in std::fs::read_dir(root.join("plugins/claude-code/commands")).unwrap() {
            let path = e.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for (i, _) in text.match_indices("!`") {
                let cmd = line_at(&text, i);
                lines += 1;
                if cmd.contains("ensure-clax.sh\"`") {
                    continue; // the wrapper alone, printing the binary's path
                }
                assert!(runs_through_wrapper(cmd), "{}: {cmd}", path.display());
            }
        }
        assert!(lines >= 8, "{lines}");
        // Every plugin's hooks.
        for p in ["claude-code", "clax", "clax-grok"] {
            let hooks: serde_json::Value =
                serde_json::from_str(&read(&format!("plugins/{p}/hooks/hooks.json"))).unwrap();
            let mut n = 0;
            for groups in hooks["hooks"].as_object().unwrap().values() {
                for g in groups.as_array().unwrap() {
                    for h in g["hooks"].as_array().unwrap() {
                        let cmd = h["command"].as_str().unwrap();
                        assert!(
                            runs_through_wrapper(cmd),
                            "plugins/{p}/hooks/hooks.json: {cmd}"
                        );
                        n += 1;
                    }
                }
            }
            assert!(n > 0, "{p}");
        }
        // Antigravity's hooks run from the plugin directory, by relative
        // path, in named groups of handlers or of `{matcher, hooks}`.
        let hooks: serde_json::Value =
            serde_json::from_str(&read("plugins/clax-antigravity/hooks.json")).unwrap();
        let mut n = 0;
        for group in hooks.as_object().unwrap().values() {
            for entries in group.as_object().unwrap().values() {
                for e in entries.as_array().unwrap() {
                    for h in e["hooks"]
                        .as_array()
                        .map_or(vec![e], |hs| hs.iter().collect())
                    {
                        let cmd = h["command"].as_str().unwrap();
                        assert!(
                            cmd.starts_with("./scripts/ensure-clax.sh exec ")
                                || cmd.starts_with("./scripts/tool-hook.sh "),
                            "plugins/clax-antigravity/hooks.json: {cmd}"
                        );
                        n += 1;
                    }
                }
            }
        }
        assert!(n > 0, "clax-antigravity");
        // Pi: it resolves the binary through the wrapper (no arguments: the
        // path; `which`: the path, never installing), then runs it directly
        // only for `--version`, `status --json` and `serve --json`, the last
        // two with CLAX_CHANNEL=agent.
        let daemon = read("plugins/pi/src/daemon.ts");
        for (i, _) in daemon.match_indices("runWrapper(") {
            let call = line_at(&daemon, i);
            assert!(
                call.starts_with("runWrapper([], ")
                    || call.starts_with("runWrapper([\"which\"], ")
                    || call.starts_with("runWrapper(args: string[]"),
                "plugins/pi/src/daemon.ts: {call}"
            );
        }
        let clax = read("plugins/pi/src/clax.ts");
        let client = read("plugins/pi/src/client.ts");
        for (file, text) in [
            ("daemon.ts", &daemon),
            ("clax.ts", &clax),
            ("client.ts", &client),
        ] {
            for (i, _) in text
                .match_indices("execFile(")
                .chain(text.match_indices("spawn("))
            {
                let call = line_at(text, i);
                if call.starts_with("spawn(opener") {
                    continue; // the browser opener, not clax
                }
                let ok = call.contains("[wrapper]")
                    || call.contains("[wrapper, ...args]")
                    || call.contains("[\"--version\"]")
                    || (call.contains("[\"status\", \"--json\"]")
                        && call.contains("CLAX_CHANNEL: \"agent\""))
                    || (call.contains("execFile(bin, args,")
                        && call.contains("CLAX_CHANNEL: \"agent\"")
                        && daemon.contains("const args = [\"serve\", \"--json\""));
                assert!(ok, "plugins/pi/src/{file}: {call}");
            }
        }
        assert!(
            clax.contains("process.env.CLAX_CHANNEL = \"agent\""),
            "the Pi extension must set CLAX_CHANNEL=agent in Pi's process"
        );
        assert!(
            client.matches("\"x-clax-channel\": \"agent\"").count() >= 2,
            "Pi's DaemonClient must send the marker on every request"
        );
    }
}

/// [`crate::router::held_open`] is the router's block of routes that hold
/// their connection open, read from its source, and rmcp's `/mcp`.
#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod held_open {
    use crate::router::held_open::{ALL, MCP, matches};

    #[test]
    fn the_held_open_list_is_the_routers_block_and_mcp() {
        let src = include_str!("../router.rs");
        let block = &src[src
            .find("// What holds its connection open")
            .expect("the block")..];
        let block = &block[..block.find(".merge(mcp)").expect("its end")];
        let mut mounted: Vec<String> = super::l10::routes(block)
            .into_iter()
            .map(|(path, _)| path)
            // A finite document, streamed so memory holds a few chunks:
            // read whole, it answers.
            .filter(|p| p != "/api/toolpath/export")
            .collect();
        assert!(include_str!("mcp.rs").contains(".route_service(\"/mcp\""));
        mounted.push(MCP.to_string());
        mounted.sort();
        let mut listed: Vec<String> = ALL.iter().map(|p| p.to_string()).collect();
        listed.sort();
        assert_eq!(mounted, listed);
    }

    #[test]
    fn a_held_open_route_matches_with_any_id_and_nothing_else() {
        for (path, held) in [
            ("/api/events", true),
            ("/api/stream", true),
            ("/api/stream/abc", false),
            ("/api/artifacts/7q3k9mzx2b4t/room", true),
            ("/api/artifacts//room", false),
            ("/api/artifacts/7q3k9mzx2b4t/live", true),
            ("/api/artifacts/7q3k9mzx2b4t/live/x", false),
            ("/api/artifacts/7q3k9mzx2b4t/threads", false),
            ("/mcp", true),
            ("/mcp/", false),
            ("/api/toolpath/export", false),
        ] {
            assert_eq!(matches(path), held, "{path}");
        }
    }
}
