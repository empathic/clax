//! Every `/api/` route's operation and how an agent reaches it over MCP: a
//! route or a tool added without a row here fails.
//!
//! What this cannot see: a control that calls no route, a new control on a
//! route already listed, and a control that calls an exempt route. The first
//! two need a declaration in the shell itself.

use std::collections::{BTreeMap, BTreeSet};

use super::l10::{function, method_handlers, module_source_opt, routes};

/// The rows of [`CATALOG`] marked `gap`. It may only go down: lower it with
/// the row a new tool closes.
const GAPS: usize = 164;

/// One route a line: method, path, operation and reach. The operation's ID is
/// `https://idem.is/operation/clax/<operation>`; two routes that do the same
/// thing share one. The reach is one of
///
/// - tool names, comma-separated: these tools call the route.
/// - `held:<tool>`: the tool calls it, and an agent's call waits for the
///   owner's confirmation.
/// - `gap`: a control of the shell no tool reaches yet.
/// - `exempt:answer`: the person's own answer, sign-in or proof of presence.
///   An agent that made it would approve its own request.
/// - `exempt:secret`: it takes or hands out a credential, which no tool call
///   may carry.
/// - `exempt:wire`: the protocol of a page's runtime, a plugin, the CLI, the
///   extension or another Clax, behind no control of the shell.
/// - `exempt:state`: what one browser keeps of its own viewer.
const CATALOG: &str = "
GET /api/sessions session.list gap
POST /api/sessions session.register exempt:wire
POST /api/sessions/join session.join exempt:wire
GET /api/sessions/{id} session.read status
PATCH /api/sessions/{id} session.update status
GET /api/artifacts artifact.list list
POST /api/artifacts artifact.create publish
GET /api/artifacts/{aid} artifact.read read,status
POST /api/artifacts/{aid}/fork artifact.fork fork
PATCH /api/artifacts/{aid} artifact.update pin,unpin,publish_public
DELETE /api/artifacts/{aid} artifact.delete held:delete
GET /api/artifacts/{aid}/versions version.list versions
GET /api/artifacts/{aid}/versions/{n} version.read read
POST /api/artifacts/{aid}/versions version.create publish
GET /api/artifacts/{aid}/files file.list read
GET /api/artifacts/{aid}/head artifact.head exempt:wire
GET /api/artifacts/{aid}/versions/{n}/bundle bundle.read exempt:wire
PUT /api/artifacts/{aid}/versions/{n}/bundle bundle.put exempt:wire
POST /api/artifacts/{aid}/installs artifact.record_install exempt:wire
GET /api/tags tag.list tags
POST /api/tags tag.create gap
PATCH /api/tags/{tag_id} tag.update gap
DELETE /api/tags/{tag_id} tag.delete held:tag_delete
PUT /api/artifacts/{aid}/tags artifact.set_tags gap
PATCH /api/artifacts/{aid}/tags artifact.tag tag
GET /api/artifacts/{aid}/versions/{n}/files/{*path} file.read read
GET /api/artifacts/{aid}/assets asset.list gap
POST /api/artifacts/{aid}/assets asset.create asset_upload
DELETE /api/artifacts/{aid}/assets/{asset_id} asset.delete gap
GET /api/artifacts/{aid}/presence presence.read gap
GET /api/artifacts/{aid}/working working.read gap
GET /api/working working.list gap
GET /api/threads thread.list_all gap
GET /api/artifacts/{aid}/threads thread.list comments_read
POST /api/artifacts/{aid}/threads thread.create comments_create
GET /api/artifacts/{aid}/threads/{tid} thread.read comments_read
GET /api/artifacts/{aid}/threads/{tid}/annotation annotation.read gap
DELETE /api/artifacts/{aid}/threads/{tid} thread.delete held:comments_delete
GET /api/artifacts/{aid}/threads/{tid}/clip thread.clip_read comments_read
POST /api/artifacts/{aid}/threads/{tid}/comments thread.reply comments_reply
POST /api/artifacts/{aid}/threads/{tid}/resolve thread.resolve comments_resolve
POST /api/artifacts/{aid}/threads/{tid}/reopen thread.reopen comments_reopen
POST /api/artifacts/{aid}/threads/{tid}/send thread.send gap
POST /api/artifacts/{aid}/threads:send thread.send_batch gap
POST /api/sessions/{id}/threads/{tid}/handoff thread.handoff comments_handoff
GET /api/artifacts/{aid}/docs document.list db_list,db_query
GET /api/artifacts/{aid}/docs/{*path} document.read db_get
PUT /api/artifacts/{aid}/docs/{*path} document.put db_set
PATCH /api/artifacts/{aid}/docs/{*path} document.update db_update
DELETE /api/artifacts/{aid}/docs/{*path} document.delete db_delete
POST /api/artifacts/{aid}/docs:batch document.batch db_batch
POST /api/artifacts/{aid}/docs:str_replace document.str_replace db_str_replace
POST /api/artifacts/{aid}/docs:acquire document.acquire exempt:wire
GET /api/sessions/{id}/feedback feedback.read wait_for_feedback
GET /api/sessions/{id}/notices notice.list exempt:wire
POST /api/sessions/{id}/feedback/ack feedback.acknowledge wait_for_feedback
GET /api/sessions/{id}/working working.read_own exempt:wire
POST /api/sessions/{id}/working/renew working.renew exempt:wire
POST /api/sessions/{id}/working/end working.end exempt:wire
PUT /api/sessions/{id}/working/{aid} working.put working
DELETE /api/sessions/{id}/working/{aid} working.delete working
PUT /api/sessions/{id}/drafts/{aid} draft.put draft
DELETE /api/sessions/{id}/drafts/{aid} draft.end draft
POST /api/sessions/{id}/git-token/{aid} git.token_create git_remote
GET /api/sessions/{id}/watches watch.list status
PUT /api/sessions/{id}/watches/{aid} watch.put watch
DELETE /api/sessions/{id}/watches/{aid} watch.delete watch
POST /api/sessions/{id}/questions question.create ask
GET /api/sessions/{id}/questions/{qid} question.read_own ask
POST /api/sessions/{id}/questions/{qid}/withdraw question.withdraw ask
POST /api/sessions/{id}/questions/{qid}/release question.release_own exempt:wire
POST /api/sessions/{id}/questions:terminal question.report_terminal exempt:wire
POST /api/sessions/{id}/approvals approval.request publish_public
GET /api/sessions/{id}/approvals/{rid} approval.read_request publish_public
GET /api/approvals approval.list gap
GET /api/approvals/requests approval.list_requests gap
GET /api/agents agent.list gap
GET /api/resolve link.resolve read,comments_read
POST /api/sessions/{id}/tool-calls tool_call.report exempt:wire
POST /api/sessions/{id}/tool-call-ids tool_call.link exempt:wire
GET /api/sessions/{id}/where-to-ask session.where_to_ask where_to_ask
POST /api/sessions/{id}/terminal session.set_terminal exempt:wire
GET /api/queues queue.list queue_list
POST /api/queue-requests queue_request.create queue_request
GET /api/queue-requests/{id} queue_request.read queue_request
POST /api/queue-requests/{id}/take queue_request.take queue_request
GET /api/queues/{qid}/reports report.list queue_list
POST /api/queues/{qid}/reports report.create queue_file
POST /api/queues/{qid}/watch queue.watch queue_watch
DELETE /api/queues/{qid}/watch queue.unwatch queue_watch
GET /api/queues/{qid}/reports/{tid} report.read queue_get
GET /api/queues/{qid}/reports/{tid}/clip report.clip_read queue_get
POST /api/queues/{qid}/reports/{tid}/claim report.claim queue_claim
POST /api/queues/{qid}/reports/{tid}/renew report.renew queue_renew
POST /api/queues/{qid}/reports/{tid}/release report.release queue_release
POST /api/queues/{qid}/reports/{tid}/comments report.reply queue_reply
POST /api/queues/{qid}/reports/{tid}/resolve report.resolve queue_resolve
PATCH /api/queues/{qid}/reports/{tid} report.update gap
PATCH /api/queues/{qid}/reports/{tid}/artifact report.set_artifact gap
POST /api/queues/{qid}/reports/{tid}/fix report.fix queue_fix
GET /api/queues/{qid}/reports/{tid}/diagnostics report.diagnostics_read queue_get
GET /api/queues/{qid}/reports/{tid}/comments/{cid}/clip report.clip_read queue_get
GET /api/admin/people person.list_flags gap
PUT /api/admin/people/{person}/credits person.set_credits gap
PUT /api/admin/people/{person}/flags person.set_flags gap
PUT /api/admin/people/{person}/role person.set_role gap
POST /api/admin/perf/calibrate perf.calibrate exempt:wire
GET /api/admin/perf/verify perf.verify exempt:wire
GET /api/admin/pricing pricing.read gap
PUT /api/admin/pricing pricing.update gap
POST /api/admin/pricing/catalog/refresh pricing.refresh gap
DELETE /api/admin/pricing/models pricing.delete_model gap
POST /api/admin/pricing/models pricing.put_model gap
POST /api/admin/pricing/tokenulator pricing.import gap
GET /api/admin/provider provider.read gap
PUT /api/admin/provider provider.update gap
GET /api/admin/provider/failures provider.list_failures gap
DELETE /api/admin/provider/key provider_key.delete gap
PUT /api/admin/provider/key provider_key.put exempt:secret
GET /api/admin/provider/models provider.list_models gap
POST /api/admin/provider/test provider.test gap
GET /api/admin/queues queue_policy.read gap
PUT /api/admin/queues queue_policy.update gap
POST /api/admin/shutdown daemon.stop exempt:wire
GET /api/admin/usage usage.read_all gap
GET /api/admin/web web.read gap
PUT /api/admin/web web.update gap
DELETE /api/admin/web/token web_token.delete gap
PUT /api/admin/web/token web_token.put exempt:secret
GET /api/agent-read-consents read_consent.list gap
DELETE /api/agent-read-consents/{reader}/{source} read_consent.delete gap
PUT /api/agent-read-consents/{reader}/{source} read_consent.put gap
DELETE /api/agents/{handle} agent.end gap
PUT /api/agents/{handle} agent.rename gap
DELETE /api/agents/{handle}/elevate agent.unelevate gap
PUT /api/agents/{handle}/elevate agent.elevate gap
PUT /api/agents/{handle}/narrow agent.narrow gap
POST /api/approvals approval.create gap
POST /api/approvals/requests/{rid}/decide approval.decide exempt:answer
DELETE /api/approvals/{id} approval.revoke gap
GET /api/artifacts/{aid}/analytics analytics.read gap
GET /api/artifacts/{aid}/approves-first artifact.approves_first exempt:wire
PUT /api/artifacts/{aid}/capability-approval permission.grant exempt:answer
DELETE /api/artifacts/{aid}/capability-approval/{name} permission.revoke gap
GET /api/artifacts/{aid}/db-grants db_grant.list gap
DELETE /api/artifacts/{aid}/db-grants/{source} db_grant.revoke gap
PUT /api/artifacts/{aid}/db-grants/{source} db_grant.create held:grant_access
GET /api/artifacts/{aid}/docs:collections collection.list gap
GET /api/artifacts/{aid}/drafts draft.list_artifact gap
POST /api/artifacts/{aid}/frame-load frame_load.check exempt:wire
GET /api/artifacts/{aid}/git-token git.token_list gap
POST /api/artifacts/{aid}/git-token git.token_create exempt:secret
GET /api/artifacts/{aid}/live live_page.read gap
DELETE /api/artifacts/{aid}/net-grants net_grant.revoke gap
GET /api/artifacts/{aid}/net-grants net_grant.list gap
PUT /api/artifacts/{aid}/net-grants net_grant.create held:grant_access
POST /api/artifacts/{aid}/net:fetch net.fetch exempt:wire
GET /api/artifacts/{aid}/permissions permission.read permissions
POST /api/artifacts/{aid}/push copy.publish publish_public
GET /api/artifacts/{aid}/remotes copy.list gap
DELETE /api/artifacts/{aid}/remotes/{rid} copy.unlink gap
PATCH /api/artifacts/{aid}/remotes/{rid} copy.update gap
PUT /api/artifacts/{aid}/remotes/{rid}/bundle copy.put_bundle exempt:wire
POST /api/artifacts/{aid}/remotes/{rid}/retry copy.retry gap
GET /api/artifacts/{aid}/room room.join exempt:wire
GET /api/artifacts/{aid}/sample sample.read exempt:wire
POST /api/artifacts/{aid}/sample sample.create exempt:wire
DELETE /api/artifacts/{aid}/sample-grant sample_grant.revoke gap
GET /api/artifacts/{aid}/sample-grant sample_grant.read gap
PUT /api/artifacts/{aid}/sample-grant sample_grant.create held:grant_access
POST /api/artifacts/{aid}/sample/{call}/tool_result sample.put_result exempt:wire
POST /api/artifacts/{aid}/site-code site_code.create exempt:secret
GET /api/artifacts/{aid}/snapshot snapshot.read exempt:wire
POST /api/artifacts/{aid}/unsent:drop copy.drop_unsent gap
POST /api/artifacts/{aid}/versions:restore version.restore gap
POST /api/artifacts:new artifact.create_from_brief gap
GET /api/audit audit.list gap
GET /api/audit/{seq} audit.read gap
GET /api/bot/runs bot_run.list gap
POST /api/bot/runs bot_run.create gap
GET /api/bot/runs/{id} bot_run.read gap
POST /api/bot/runs/{id}/cancel bot_run.cancel gap
GET /api/bot/runs/{id}/draft/ bot_run.read_draft gap
GET /api/bot/runs/{id}/draft/{*path} bot_run.read_draft gap
GET /api/bot/runs/{id}/events bot_run.read_events gap
GET /api/bot/surfaces bot_surface.list exempt:wire
PUT /api/bot/surfaces/{name} bot_surface.put exempt:wire
PUT /api/bot/surfaces/{name}/content bot_surface.put_content exempt:wire
GET /api/bot/surfaces/{name}/content/{id} bot_surface.read_content exempt:wire
PUT /api/bot/surfaces/{name}/joins bot_surface.put_joins exempt:wire
POST /api/bot/surfaces/{name}/runs bot_surface.start_run exempt:wire
GET /api/bot/surfaces/{name}/runs/{id} bot_surface.read_run exempt:wire
POST /api/bot/surfaces/{name}/runs/{id}/messages bot_surface.send exempt:wire
POST /api/bot/surfaces/{name}/serve bot_surface.serve exempt:wire
DELETE /api/browser-login browser.sign_out exempt:answer
GET /api/browser-login browser.read_sign_in exempt:answer
POST /api/browser-login browser.create_sign_in open
POST /api/browser-login/retire browser.retire_sign_in exempt:answer
POST /api/client-imports/{key} client_import.create exempt:wire
GET /api/confirmations confirmation.list exempt:answer
GET /api/confirmations/{id} confirmation.read delete,comments_delete,tag_delete,grant_access
POST /api/confirmations/{id} confirmation.answer exempt:answer
POST /api/core/trim daemon.trim exempt:wire
GET /api/drafts app_draft.list gap
POST /api/drafts app_draft.create gap
DELETE /api/drafts/{id} app_draft.delete gap
POST /api/drafts/{id}/renders app_draft.render exempt:wire
GET /api/events event.stream exempt:wire
GET /api/extension extension.read gap
DELETE /api/extension/credentials extension.revoke gap
POST /api/extension/credentials extension.create_credential exempt:secret
GET /api/grants grant.list gap
POST /api/grants grant.request exempt:wire
DELETE /api/grants/{gid} grant.delete gap
POST /api/grants/{gid}/approve grant.approve exempt:answer
DELETE /api/grants/{gid}/continue grant.stop_continuing gap
POST /api/grants/{gid}/continue grant.continue exempt:answer
POST /api/grants/{gid}/deny grant.deny exempt:answer
DELETE /api/grants/{gid}/token grant.revoke_token gap
GET /api/inbox inbox.list inbox
POST /api/inbox/read inbox.mark_all_read inbox_mark
GET /api/inbox/summary inbox.summary inbox
GET /api/inbox/{id} inbox.read inbox
POST /api/inbox/{id}/read inbox.mark_read inbox_mark
POST /api/inbox/{id}/unread inbox.mark_unread inbox_mark
GET /api/jobs job.list exempt:wire
POST /api/jobs job.create exempt:wire
DELETE /api/jobs/owner job.release_owner exempt:wire
POST /api/jobs/owner job.take_owner exempt:wire
GET /api/jobs/{id} job.read exempt:wire
PATCH /api/jobs/{id} job.update exempt:wire
PUT /api/jobs/{id}/questions/{qid} job.put_question exempt:wire
POST /api/jobs/{id}/steps/{key} job.record_step exempt:wire
DELETE /api/jobs/{id}/threads/{tid} job.delete_thread exempt:wire
PUT /api/jobs/{id}/threads/{tid} job.put_thread exempt:wire
GET /api/live/pages live_page.resolve comments_read,watch
GET /api/live/rules live_rule.list gap
POST /api/live/rules live_rule.create gap
DELETE /api/live/rules/{id} live_rule.delete gap
GET /api/live/site live_site.read gap
GET /api/live/sites live_site.list gap
POST /api/live/sites/answer live_site.answer exempt:answer
POST /api/live/sites/join live_site.join gap
POST /api/live/sites/split live_site.split gap
GET /api/live/sites/suggest live_site.suggest gap
POST /api/live/snapshots live_snapshot.create exempt:wire
POST /api/live/threads live_thread.create gap
POST /api/live/threads/{tid}/move live_thread.move gap
GET /api/me/bot bot_settings.read gap
PUT /api/me/bot bot_settings.update gap
DELETE /api/me/bot/key bot_key.delete gap
PUT /api/me/bot/key bot_key.put exempt:secret
POST /api/me/bot/purchase credit.purchase exempt:answer
POST /api/me/bot/purchase/confirm credit.confirm_purchase exempt:answer
GET /api/me/flags flag.read exempt:state
GET /api/me/usage usage.read usage
GET /api/passkeys passkey.list gap
POST /api/passkeys passkey.create exempt:answer
POST /api/passkeys/challenge passkey.challenge exempt:answer
PUT /api/passkeys/settings passkey.update_settings exempt:answer
POST /api/passkeys/{id}/remove passkey.delete exempt:answer
GET /api/people person.list gap
GET /api/people/invites invite.list gap
POST /api/people/invites invite.create gap
DELETE /api/people/invites/{id} invite.delete gap
GET /api/people/me person.read_self gap
PUT /api/people/me/grants/{gid}/narrow grant.narrow gap
GET /api/people/me/raises raise.list gap
DELETE /api/people/{pid} person.revoke gap
POST /api/people/{pid}/reinstate person.reinstate gap
PUT /api/people/{pid}/rights person.set_rights gap
GET /api/push push.read gap
GET /api/questions question.list gap
GET /api/questions/{qid} question.read gap
POST /api/questions/{qid}/answer question.answer exempt:answer
POST /api/questions/{qid}/decline question.decline exempt:answer
POST /api/questions/{qid}/pull question.pull exempt:answer
POST /api/questions/{qid}/release question.release exempt:answer
GET /api/queue-requests queue_request.list gap
POST /api/queue-requests/{id}/approve queue_request.approve exempt:answer
POST /api/queue-requests/{id}/deny queue_request.deny exempt:answer
POST /api/queues queue.create gap
DELETE /api/queues/{qid} queue.delete gap
PATCH /api/queues/{qid} queue.update gap
GET /api/queues/{qid}/installs queue_install.list gap
POST /api/queues/{qid}/installs queue_install.create gap
DELETE /api/queues/{qid}/installs/{iid} queue_install.delete gap
PATCH /api/queues/{qid}/installs/{iid} queue_install.update gap
GET /api/queues/{qid}/members queue_member.list gap
PUT /api/queues/{qid}/members queue_member.add gap
DELETE /api/queues/{qid}/members/pending/{id} queue_member.delete_pending gap
DELETE /api/queues/{qid}/members/{public_id} queue_member.delete gap
PUT /api/queues/{qid}/members/{public_id} queue_member.update gap
POST /api/queues/{qid}/page-reporter-token page_reporter.create_token exempt:secret
GET /api/queues/{qid}/people queue_member.list_candidates gap
POST /api/queues/{qid}/reports/{tid}/reopen report.reopen gap
POST /api/queues/{qid}/reports/{tid}/verify report.verify gap
GET /api/queues/{qid}/responders queue_responder.list gap
PUT /api/queues/{qid}/responders queue_responder.update gap
POST /api/queues/{qid}/responders/redeem queue_responder.redeem exempt:wire
GET /api/queues/{qid}/service-grants queue_grant.list gap
POST /api/queues/{qid}/service-grants queue_grant.create exempt:secret
DELETE /api/queues/{qid}/service-grants/{gid} queue_grant.delete gap
GET /api/remotes remote.list connect_instance
POST /api/remotes remote.create exempt:answer
GET /api/remotes/mutes mute.list gap
DELETE /api/remotes/mutes/{origin} mute.delete gap
POST /api/remotes/requests remote_request.create connect_instance
GET /api/remotes/requests/{id} remote_request.read connect_instance
POST /api/remotes/requests/{id}/answer remote_request.answer exempt:answer
DELETE /api/remotes/{id} remote.delete gap
GET /api/remotes/{id}/apps remote_app.list gap
DELETE /api/remotes/{id}/artifacts/{raid} remote_app.unpublish gap
GET /api/remotes/{id}/artifacts/{raid} remote_artifact.read read
POST /api/remotes/{id}/artifacts/{raid}/comments thread.reply_page exempt:wire
POST /api/remotes/{id}/artifacts/{raid}/git-token git.token_create gap
GET /api/remotes/{id}/artifacts/{raid}/head remote_artifact.head exempt:wire
POST /api/remotes/{id}/artifacts/{raid}/installs remote_artifact.record_install exempt:wire
GET /api/remotes/{id}/artifacts/{raid}/sharing share.list gap
PUT /api/remotes/{id}/artifacts/{raid}/sharing/comments share.set_comments gap
PUT /api/remotes/{id}/artifacts/{raid}/sharing/link share.set_link gap
PUT /api/remotes/{id}/artifacts/{raid}/sharing/shares share.put gap
DELETE /api/remotes/{id}/artifacts/{raid}/sharing/shares/{sid} share.delete gap
GET /api/remotes/{id}/artifacts/{raid}/threads thread.list comments_read
POST /api/remotes/{id}/artifacts/{raid}/threads thread.create gap
GET /api/remotes/{id}/artifacts/{raid}/threads/{tid} thread.read comments_read
POST /api/remotes/{id}/artifacts/{raid}/threads/{tid}/comments thread.reply comments_reply
POST /api/remotes/{id}/artifacts/{raid}/threads/{tid}/handoff thread.handoff comments_handoff
POST /api/remotes/{id}/artifacts/{raid}/threads/{tid}/reopen thread.reopen comments_reopen
POST /api/remotes/{id}/artifacts/{raid}/threads/{tid}/resolve thread.resolve comments_resolve
GET /api/remotes/{id}/artifacts/{raid}/versions/{n}/bundle bundle.read exempt:wire
GET /api/remotes/{id}/artifacts/{raid}/versions/{n}/files file.list read
GET /api/remotes/{id}/artifacts/{raid}/versions/{n}/files/{*path} file.read read
POST /api/remotes/{id}/links remote_app.link gap
POST /api/remotes/{id}/poll remote.poll exempt:wire
GET /api/sample sample_settings.read gap
PUT /api/sample/key sample_key.put exempt:secret
DELETE /api/sessions/{id}/live-watches watch.delete watch
PUT /api/sessions/{id}/live-watches watch.put watch
DELETE /api/sessions/{id}/remote-watches watch.delete watch
PUT /api/sessions/{id}/remote-watches watch.put watch
GET /api/settings setting.read gap
PUT /api/settings setting.update gap
GET /api/sign sign.list exempt:answer
POST /api/sign/queue sign.queue exempt:answer
GET /api/stream event.stream exempt:wire
POST /api/stream/{id} event.subscribe exempt:wire
GET /api/token token.read exempt:secret
POST /api/tool-calls tool_call.report exempt:wire
GET /api/toolpath/export toolpath.export gap
GET /api/toolpath/status toolpath.read gap
GET /api/viewers viewer.list gap
GET /api/viewers/me viewer.read exempt:state
PUT /api/viewers/me viewer.update exempt:state
GET /api/viewers/me/attention viewer.read_attention exempt:state
PUT /api/viewers/me/looked viewer.set_looked exempt:state
PUT /api/viewers/me/presence viewer.set_presence exempt:state
GET /api/viewers/me/seen viewer.read_seen exempt:state
PUT /api/viewers/me/seen viewer.set_seen exempt:state
GET /api/web-push push.read_subscription exempt:state
DELETE /api/web-push/subscriptions push.unsubscribe exempt:state
POST /api/web-push/subscriptions push.subscribe exempt:state
GET /api/hosted/me account.read gap
POST /api/hosted/legal/agree legal.agree exempt:answer
POST /api/hosted/setup account.create exempt:answer
GET /api/hosted/invites/{code} invite.read exempt:answer
POST /api/hosted/invites/{code}/accept invite.accept exempt:answer
POST /api/hosted/signin-links signin_link.create exempt:secret
POST /api/hosted/owner-signin-link signin_link.create_owner exempt:secret
GET /api/hosted/signin-links/{code} signin_link.read exempt:answer
POST /api/hosted/signin-links/{code}/accept signin_link.accept exempt:answer
POST /api/hosted/signout browser.sign_out exempt:answer
GET /api/hosted/agent-tokens agent_token.list gap
POST /api/hosted/agent-tokens agent_token.create exempt:secret
DELETE /api/hosted/agent-tokens/{id} agent_token.delete gap
DELETE /api/hosted/agent-token agent_token.delete_own exempt:wire
GET /api/hosted/links share.list_links gap
PUT /api/hosted/artifacts/{aid}/link share.set_link gap
GET /api/hosted/artifacts/{aid}/sharing share.list gap
PUT /api/hosted/artifacts/{aid}/shares share.put gap
PUT /api/hosted/artifacts/{aid}/comments share.set_comments gap
GET /api/hosted/apps remote_app.list gap
DELETE /api/hosted/artifacts/{aid}/shares/{sid} share.delete gap
GET /api/hosted/public artifact.list_public gap
POST /api/hosted/device/code device.request exempt:wire
POST /api/hosted/device/token device.take_token exempt:secret
GET /api/hosted/device/{code} device.read exempt:answer
POST /api/hosted/device/{code}/approve device.approve exempt:answer
POST /api/hosted/device/{code}/deny device.deny exempt:answer
";

const EXEMPT: [&str; 4] = ["answer", "secret", "wire", "state"];

struct Row {
    operation: &'static str,
    reach: &'static str,
}

/// The catalog by `METHOD path`.
fn catalog() -> BTreeMap<String, Row> {
    let mut out = BTreeMap::new();
    for line in CATALOG.lines().filter(|l| !l.is_empty()) {
        let [method, path, operation, reach] = line.split(' ').collect::<Vec<_>>()[..] else {
            panic!("not `METHOD path operation reach`: {line}");
        };
        let row = Row { operation, reach };
        assert!(
            out.insert(format!("{method} {path}"), row).is_none(),
            "two rows for {method} {path}"
        );
    }
    out
}

/// The methods a route's handlers' text answers.
fn methods(handlers: &str) -> Vec<String> {
    let b = handlers.as_bytes();
    let mut out = Vec::new();
    for m in ["get", "post", "put", "patch", "delete"] {
        let starts_word =
            |at: usize| at == 0 || !(b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_');
        if handlers
            .match_indices(&format!("{m}("))
            .any(|(at, _)| starts_word(at))
        {
            out.push(m.to_uppercase());
        }
    }
    out
}

/// `METHOD path` of each `/api/` route the daemon and a hosted Clax mount,
/// with its handlers' text; the debug builds' `/api/_test/` left out.
fn mounted() -> BTreeMap<String, String> {
    // The two routes `hosted.rs` mounts by a constant, as their literals.
    let hosted = include_str!("../../hosted.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap()
        .replace(
            "clax_http::github::CALLBACK_PATH",
            &format!("{:?}", clax_http::github::CALLBACK_PATH),
        )
        .replace(
            ".route(SELF_REVOKE_PATH",
            &format!(".route({:?}", clax_http::hosted::SELF_REVOKE_PATH),
        );
    let mut out = BTreeMap::new();
    for src in [include_str!("../../router.rs"), hosted.as_str()] {
        for (path, handlers) in routes(src) {
            if !path.starts_with("/api/") || path.starts_with("/api/_test/") {
                continue;
            }
            let ms = methods(&handlers);
            assert!(!ms.is_empty(), "no method read from {path}: {handlers}");
            for m in ms {
                out.insert(format!("{m} {path}"), handlers.clone());
            }
        }
    }
    out
}

/// The tools a reach names.
fn tools_of(reach: &'static str) -> Vec<&'static str> {
    if reach == "gap" || reach.starts_with("exempt:") {
        return Vec::new();
    }
    reach
        .strip_prefix("held:")
        .unwrap_or(reach)
        .split(',')
        .collect()
}

#[test]
fn every_api_route_has_an_operation() {
    let (rows, routes) = (catalog(), mounted());
    let missing: Vec<_> = routes.keys().filter(|r| !rows.contains_key(*r)).collect();
    let stale: Vec<_> = rows.keys().filter(|r| !routes.contains_key(*r)).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "CATALOG lacks a row for {missing:#?}\nand has rows for routes not mounted: {stale:#?}"
    );
}

#[test]
fn every_operation_is_named_resource_dot_verb() {
    let word = |s: &str| {
        s.starts_with(|c: char| c.is_ascii_lowercase())
            && s.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    };
    for (route, row) in catalog() {
        assert!(
            row.operation
                .split_once('.')
                .is_some_and(|(r, v)| word(r) && word(v)),
            "{route}: `{}` is not <resource>.<verb>",
            row.operation
        );
        if let Some(why) = row.reach.strip_prefix("exempt:") {
            assert!(EXEMPT.contains(&why), "{route}: no exemption `{why}`");
        }
    }
}

#[test]
fn every_tool_reaches_a_route_and_every_named_tool_exists() {
    let tools: BTreeSet<String> = clax_mcp::ClaxTools::tools()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    let mut named = BTreeSet::new();
    for (route, row) in catalog() {
        for t in tools_of(row.reach) {
            assert!(tools.contains(t), "{route}: no tool `{t}`");
            named.insert(t.to_string());
        }
    }
    let unlisted: Vec<_> = tools.difference(&named).collect();
    assert!(unlisted.is_empty(), "in no row of CATALOG: {unlisted:?}");
}

/// A row's `held:` is what its handler does: it asks for the confirmation.
#[test]
fn every_held_route_asks_for_the_confirmation() {
    let routes = mounted();
    let mut held = 0;
    for (route, row) in catalog() {
        if !row.reach.starts_with("held:") {
            continue;
        }
        let method = route.split(' ').next().unwrap();
        let (_, module, f) = method_handlers(&routes[&route])
            .into_iter()
            .find(|(m, _, _)| m == method)
            .unwrap_or_else(|| panic!("no handler read for {route}"));
        let src = module_source_opt(&module).unwrap_or_else(|| panic!("no source of {module}"));
        assert!(
            function(src, &f).contains("require_confirmation("),
            "{route} is held:, and {module}::{f} asks for no confirmation"
        );
        held += 1;
    }
    assert_eq!(held, 6);
}

#[test]
fn the_gaps_only_shrink() {
    let gaps = catalog().values().filter(|r| r.reach == "gap").count();
    assert_eq!(
        gaps, GAPS,
        "a new route the shell calls needs a tool; when a gap closed, lower GAPS"
    );
}
