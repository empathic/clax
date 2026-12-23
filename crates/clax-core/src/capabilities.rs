//! Validation of the declared `capabilities` object (spec §6 publish body,
//! §9). The declaration is a full set: the store replaces the stored object
//! with it; omitting it keeps the stored one and `{}` clears it.

use crate::contract::Version;
use crate::db::{ReadDecl, Rules};
use crate::{CoreError, Result};
use serde_json::Value;

fn bad(message: impl Into<String>) -> CoreError {
    CoreError::invalid("invalid_capabilities", message)
}

/// Accepts a JSON object whose every value is an object. `version` is a key
/// every capability reserves: when present it is a string
/// `<major>.<minor>` ([`Version`]), checked before the rules of each
/// capability, and no capability uses the key for anything else (that the
/// version is served is [`crate::contract::check`]'s). `db.rules` must pass
/// [`Rules::from_capabilities`]; `db.read` and `db.share` must pass
/// [`ReadDecl::check`] (the check that a list does not name its own artifact
/// is made where the artifact's ID is known); `comments.composer_only` and
/// `comments.customAnchors` are booleans; `user.scopes` is an array of
/// `"profile"` and `"email"`; `room.topics` must pass
/// [`Topics::from_capabilities`](crate::room::Topics::from_capabilities); `net.hosts` must pass
/// [`net_hosts`]; `frame` must pass [`crate::frame::check`] (its own-ID check,
/// [`check_for`], is made where the artifact's ID is known); `shell` takes no
/// options but `version`. Other names are stored as given.
///
/// # Errors
/// `invalid_capabilities` naming the first problem.
pub fn validate(caps: &Value) -> Result<()> {
    let obj = caps
        .as_object()
        .ok_or_else(|| bad("capabilities must be a JSON object"))?;
    for (name, cfg) in obj {
        if !cfg.is_object() {
            return Err(bad(format!(
                "capabilities.{name} must be an object ({{}} for defaults)"
            )));
        }
        if let Some(v) = cfg.get("version")
            && v.as_str().and_then(|s| s.parse::<Version>().ok()).is_none()
        {
            return Err(bad(format!(
                "capabilities.{name}.version is \"<major>.<minor>\", such as \"1.0\"; {v} is not"
            )));
        }
    }
    Rules::from_capabilities(caps)?;
    ReadDecl::check(caps)?;
    crate::room::Topics::from_capabilities(caps)?;
    net_hosts(caps)?;
    crate::frame::check(caps)?;
    if obj
        .get("shell")
        .and_then(Value::as_object)
        .is_some_and(|o| o.keys().any(|k| k != "version"))
    {
        return Err(bad("capabilities.shell takes no options: declare it as {}"));
    }
    if let Some(c) = obj.get("comments") {
        for k in ["composer_only", "customAnchors"] {
            if c.get(k).is_some_and(|v| !v.is_boolean()) {
                return Err(bad(format!(
                    "capabilities.comments.{k} must be true or false"
                )));
            }
        }
    }
    if let Some(scopes) = obj.get("user").and_then(|u| u.get("scopes")) {
        let ok = scopes.as_array().is_some_and(|a| {
            a.iter()
                .all(|s| matches!(s.as_str(), Some("profile" | "email")))
        });
        if !ok {
            return Err(bad(
                "capabilities.user.scopes is an array of \"profile\" and \"email\"",
            ));
        }
    }
    Ok(())
}

/// The checks of [`validate`] that need the artifact's ID `own`: that no
/// list of `db.read`, `db.share.read`, `frame.sites` or `frame.share` names
/// the artifact itself. Run where the ID is known (a `PATCH`, a publish or
/// push to an existing artifact), after [`validate`].
///
/// # Errors
/// `invalid_capabilities` naming the list and entry.
pub fn check_for(caps: &Value, own: &str) -> Result<()> {
    ReadDecl::from_capabilities(caps, own)?;
    crate::frame::check_for(caps, own)
}

/// Most hosts one `net` declaration may list.
pub const MAX_NET_HOSTS: usize = 32;

/// The `net.hosts` entry that stands for every host: a declaration that
/// lists it asks for any site, and its approval and grant cover any host.
pub const ANY_HOST: &str = "*";

/// How a `net.hosts` entry is named to a person: itself, or `any site`
/// for [`ANY_HOST`].
#[must_use]
pub fn host_words(host: &str) -> &str {
    if host == ANY_HOST { "any site" } else { host }
}

/// Whether `h` is a lowercase DNS name with at least two labels whose last
/// label is not numeric (so never an IP address), without a port, a
/// wildcard or a trailing dot.
fn is_host_name(h: &str) -> bool {
    let labels: Vec<&str> = h.split('.').collect();
    h.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && !labels[labels.len() - 1].bytes().all(|b| b.is_ascii_digit())
}

/// The hosts `capabilities.net.hosts` declares, in declaration order: `None`
/// when `net` is not declared. A declared `net` lists 1 to
/// [`MAX_NET_HOSTS`] distinct entries, each a lowercase host name
/// (`api.example.com`; no scheme, port, path, partial wildcard or IP
/// address) or [`ANY_HOST`].
///
/// # Errors
/// `invalid_capabilities` naming the problem.
pub fn net_hosts(caps: &Value) -> Result<Option<Vec<String>>> {
    let Some(net) = caps.get("net") else {
        return Ok(None);
    };
    let hosts = net
        .get("hosts")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("capabilities.net.hosts is an array of host names"))?;
    if hosts.is_empty() || hosts.len() > MAX_NET_HOSTS {
        return Err(bad(format!(
            "capabilities.net.hosts lists 1 to {MAX_NET_HOSTS} hosts"
        )));
    }
    let mut out: Vec<String> = Vec::with_capacity(hosts.len());
    for h in hosts {
        let h = h
            .as_str()
            .filter(|h| *h == ANY_HOST || is_host_name(h))
            .ok_or_else(|| {
                bad(format!(
                    "capabilities.net.hosts: {h} is not a lowercase host name such as \"api.example.com\", nor \"*\" for any site"
                ))
            })?;
        if !out.iter().any(|o| o == h) {
            out.push(h.to_string());
        }
    }
    Ok(Some(out))
}

/// The capabilities that reach past the page, and so need the owner's
/// approval before a version's declaration of them takes effect. The rest
/// (`db`, `comments`, `user`, `room`, `artifact/self`, `assets`,
/// `downloads`, `home`) act only inside the artifact and its own account's
/// view of it.
pub const GATED: &[&str] = &[
    "net", "sample", "account", "shell", "notify", "share", "file", "camera", "location",
];

/// A capability's list each of whose entries waits for approval on its
/// own: `net.hosts` and `frame.sites`. The active declaration
/// ([`in_force`]) cuts the list to the approved entries; a version that
/// drops an entry un-approves it ([`narrow`]). What goes when none remains
/// is [`Self::whole`]'s.
struct GatedList {
    capability: &'static str,
    key: &'static str,
    /// Whether the capability is nothing without its list: then it goes
    /// with its last entry (`net`, whose other options grant nothing
    /// alone). Otherwise only the key goes, and the capability with it
    /// when nothing but its `version` is left (`frame`, whose `share`
    /// stands alone).
    whole: bool,
    /// The entries of the list in a declaration, each once, in first
    /// mention order: what waits, what is approved and what is active are
    /// all read through it, so they agree.
    entries: fn(&Value) -> Vec<String>,
}

const NET_HOSTS: GatedList = GatedList {
    capability: "net",
    key: "hosts",
    whole: true,
    entries: net_hosts_of,
};

const FRAME_SITES: GatedList = GatedList {
    capability: "frame",
    key: "sites",
    whole: false,
    entries: frame_sites_of,
};

/// The string entries of `caps.net.hosts`, each once; anything else is
/// skipped, so a malformed declaration yields no entries rather than an
/// error.
fn net_hosts_of(caps: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in caps
        .get("net")
        .and_then(|c| c.get("hosts"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !out.iter().any(|o| o == e) {
            out.push(e.to_string());
        }
    }
    out
}

/// `caps.frame.sites` as the site policy reads it
/// ([`crate::frame::frame_sites`]): none when `frame` does not pass
/// [`crate::frame::check`], so a malformed declaration stored before `frame`
/// was validated neither waits on nor is approved for a site it never
/// frames.
fn frame_sites_of(caps: &Value) -> Vec<String> {
    crate::frame::frame_sites(caps)
        .iter()
        .map(|id| id.as_str().to_string())
        .collect()
}

impl GatedList {
    /// The entries of `caps.<capability>.<key>` ([`Self::entries`]).
    fn of(&self, caps: &Value) -> Vec<String> {
        (self.entries)(caps)
    }

    /// The entries of `earlier` that still count for `next`: all of them,
    /// except for a capability outside [`GATED`] declared in `next` at
    /// another major than in `earlier` ([`version_of`]), whose entries all
    /// wait again. (A [`GATED`] capability's new major waits by its name.)
    fn kept(&self, earlier: &Value, next: &Value) -> Vec<String> {
        let major = |c: &Value| c.get(self.capability).map(|v| version_of(v).major);
        if !GATED.contains(&self.capability) && major(earlier) != major(next) {
            return Vec::new();
        }
        self.of(earlier)
    }

    /// The entries of `next` that `earlier` does not cover ([`Self::kept`]).
    fn added(&self, earlier: &Value, next: &Value) -> Vec<String> {
        let had = self.kept(earlier, next);
        self.of(next)
            .into_iter()
            .filter(|e| !had.contains(e))
            .collect()
    }

    /// Cuts the list in `map` (a declaration) to the entries of `from` that
    /// `ok` holds, in `from`'s order. When none remains the capability goes
    /// if it is [`Self::whole`]; otherwise the key goes, and the capability
    /// with it when nothing but its `version` is left.
    fn cut(&self, map: &mut serde_json::Map<String, Value>, from: &Value, ok: &[String]) {
        let Some(cfg) = map.get_mut(self.capability).and_then(Value::as_object_mut) else {
            return;
        };
        let kept: Vec<Value> = self
            .of(from)
            .into_iter()
            .filter(|e| ok.contains(e))
            .map(Value::String)
            .collect();
        if kept.is_empty() && self.whole {
            map.remove(self.capability);
            return;
        }
        if kept.is_empty() {
            cfg.remove(self.key);
        } else {
            cfg.insert(self.key.into(), Value::Array(kept));
        }
        if cfg.keys().all(|k| k == "version") {
            map.remove(self.capability);
        }
    }
}

/// What one declaration adds over another: new top-level capability names,
/// new `net` hosts and new `frame` sites. Serialized as `{capabilities,
/// hosts, frames}` (`pending_capabilities`).
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Added {
    /// New top-level capability names, in the order `next` lists them (`net`
    /// among them only when the earlier declaration had none).
    pub capabilities: Vec<String>,
    /// `net` hosts the earlier declaration did not list.
    pub hosts: Vec<String>,
    /// `frame.sites` IDs the earlier declaration did not list, or all of
    /// them when `frame` is declared at another major.
    pub frames: Vec<String>,
}

impl Added {
    /// Whether nothing is added.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.capabilities.is_empty() && self.hosts.is_empty() && self.frames.is_empty()
    }
}

/// How a gated capability is named to a person: `the internet`, `Claude`,
/// `Clax's controls`. A name without a label is its own.
fn label(name: &str) -> &str {
    match name {
        "net" => "the internet",
        "sample" => "Claude",
        "account" => "sign-in",
        "shell" => "Clax's controls",
        "notify" => "notifications",
        "share" => "sharing",
        "file" => "files",
        "camera" => "the camera",
        "location" => "your location",
        "frame" => "other claxen",
        other => other,
    }
}

/// What `p` asks for, in words for a person: `the internet
/// (api.example.com), Claude, other claxen (8r4m0nay3c5v)`, or `the internet
/// (any site)` for [`ANY_HOST`]. The names come in the order the
/// declaration lists them, with `net` first when only new hosts are
/// pending; `net` carries its new hosts; new `frame` sites come last, as
/// `other claxen` with their IDs. The Clax shell's approval bar
/// (`web/shell/src/caps/approval.ts`) uses the same labels.
#[must_use]
pub fn describe(p: &Added) -> String {
    let mut names: Vec<&str> = p.capabilities.iter().map(String::as_str).collect();
    if !p.hosts.is_empty() && !names.contains(&"net") {
        names.insert(0, "net");
    }
    if !p.frames.is_empty() && !names.contains(&"frame") {
        names.push("frame");
    }
    names
        .into_iter()
        .map(|n| match n {
            "net" if !p.hosts.is_empty() => {
                let hosts: Vec<&str> = p.hosts.iter().map(|h| host_words(h)).collect();
                format!("{} ({})", label(n), hosts.join(", "))
            }
            "frame" if !p.frames.is_empty() => {
                format!("{} ({})", label(n), p.frames.join(", "))
            }
            _ => label(n).to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The version a capability's config declares (`{"version": "1.2"}`):
/// [`Version::FIRST`] when it declares none, or one that does not parse
/// (a declaration is validated before it is stored, [`validate`]).
#[must_use]
pub fn version_of(cfg: &Value) -> Version {
    cfg.get("version")
        .and_then(Value::as_str)
        .and_then(|v| v.parse().ok())
        .unwrap_or(Version::FIRST)
}

/// What `next` declares beyond `live`: new names, new `net` hosts and the
/// `frame.sites` IDs `live` does not list. A [`GATED`] name `live` declares
/// at another major ([`version_of`]) is added as a new name is, so it waits
/// for approval again, and a `frame` declared at another major adds every
/// site; a minor change adds nothing. Its `capabilities` and `hosts` are
/// the Clax app's `addedCapabilities`
/// (`apps/clax_app/lib/bundle/updater.dart`); `frames` has no counterpart
/// there.
#[must_use]
pub fn added(live: &Value, next: &Value) -> Added {
    Added {
        capabilities: next
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, cfg)| match live.get(k.as_str()) {
                None => true,
                Some(was) => {
                    GATED.contains(&k.as_str()) && version_of(was).major != version_of(cfg).major
                }
            })
            .map(|(k, _)| k.clone())
            .collect(),
        hosts: NET_HOSTS.added(live, next),
        frames: FRAME_SITES.added(live, next),
    }
}

/// What `next` declares that needs approval beyond what `approved` covers:
/// [`added`] over the approved declaration (`{}` when none is on record),
/// with `capabilities` kept to the [`GATED`] names (so never `frame`, whose
/// `share` never waits: only its sites do, in `frames`).
#[must_use]
pub fn pending(approved: Option<&Value>, next: &Value) -> Added {
    let empty = Value::Object(serde_json::Map::new());
    let mut out = added(approved.unwrap_or(&empty), next);
    out.capabilities.retain(|c| GATED.contains(&c.as_str()));
    out
}

/// The declaration of `next` that is in force given what `approved`
/// covers: `next` without the pending gated names (one declared at a major
/// not approved among them), each kept config as `next` declares it (its
/// `version` included), `net.hosts` narrowed to the approved hosts and
/// `net` dropped when none remain, and `frame.sites` narrowed to the
/// approved sites (none when `frame`'s major is not the approved one), the
/// key dropped when none remain and `frame` with it when it then holds no
/// `share`. `frame.share` is kept as declared. A `next` that is not an
/// object has nothing in force (`{}`).
#[must_use]
pub fn in_force(approved: Option<&Value>, next: &Value) -> Value {
    let empty = Value::Object(serde_json::Map::new());
    let approved = approved.unwrap_or(&empty);
    let mut out = next.clone();
    let Some(map) = out.as_object_mut() else {
        return empty;
    };
    for name in pending(Some(approved), next).capabilities {
        map.remove(&name);
    }
    for list in [NET_HOSTS, FRAME_SITES] {
        list.cut(map, next, &list.kept(approved, next));
    }
    out
}

/// What an approval of `next`, the current declaration, records when the
/// person was shown the waiting `frame.sites` entries `shown`, the
/// declaration on record before it being `before`: `next` with
/// `frame.sites` cut to the sites in `shown` and those `before` already
/// approves at `frame`'s major ([`pending`]), the key removed when none
/// remains and `frame` when nothing but its `version` is left. Everything
/// else of `next` is approved as declared. So a client that shows no frame
/// sites (`shown` empty) approves none, and they keep waiting.
///
/// # Errors
/// `invalid_args` naming the first entry of `shown` that `next` does not
/// list in `frame.sites`.
pub fn approvable(before: Option<&Value>, next: &Value, shown: &[String]) -> Result<Value> {
    let declared = FRAME_SITES.of(next);
    if let Some(stray) = shown.iter().find(|s| !declared.contains(s)) {
        return Err(CoreError::invalid(
            "invalid_args",
            format!(
                "frames names {stray}, which the current declaration does not list in frame.sites"
            ),
        ));
    }
    let empty = Value::Object(serde_json::Map::new());
    let mut ok = FRAME_SITES.kept(before.unwrap_or(&empty), next);
    ok.extend(shown.iter().cloned());
    let mut out = next.clone();
    if let Some(map) = out.as_object_mut() {
        FRAME_SITES.cut(map, next, &ok);
    }
    Ok(out)
}

/// `approved` cut to what `next` still declares: each [`GATED`] name `next`
/// lacks is removed, `net.hosts` is narrowed to the hosts `next` lists
/// (`net` removed when none remain), and `frame.sites` to the sites `next`
/// lists (the key removed when none remain, and `frame` when nothing but
/// its `version` is left); other names are kept. A `next` that is not an
/// object declares nothing. A name, host or site a version drops is so no
/// longer approved, and asks again when a later version declares it.
#[must_use]
pub fn narrow(approved: &Value, next: &Value) -> Value {
    let mut out = approved.clone();
    let Some(map) = out.as_object_mut() else {
        return out;
    };
    let declares = |k: &str| next.as_object().is_some_and(|m| m.contains_key(k));
    map.retain(|k, _| !GATED.contains(&k.as_str()) || declares(k));
    for list in [NET_HOSTS, FRAME_SITES] {
        list.cut(map, approved, &list.of(next));
    }
    out
}

/// Whether `name`'s approval can be withdrawn
/// (`DELETE /api/artifacts/<id>/capability-approval/<name>`): a [`GATED`]
/// name, or `frame`, whose withdrawal makes every `frame.sites` entry wait
/// again.
#[must_use]
pub fn withdrawable(name: &str) -> bool {
    GATED.contains(&name) || name == FRAME_SITES.capability
}

/// `approved` with `name`'s approval taken out, or `None` when it approves
/// nothing of `name`, so withdrawing would change nothing. A [`GATED`] name
/// is removed whole. For `frame` only `frame.sites` is removed (and `frame`
/// when nothing but its `version` is then left), and only when it approves
/// a site: `frame.share` never waits, so an approval holding only it
/// approves nothing to withdraw. Any other name approves nothing (`None`).
#[must_use]
pub fn withdrawn(approved: &Value, name: &str) -> Option<Value> {
    let mut out = approved.clone();
    let map = out.as_object_mut()?;
    if name == FRAME_SITES.capability {
        if FRAME_SITES.of(approved).is_empty() {
            return None;
        }
        FRAME_SITES.cut(map, approved, &[]);
        return Some(out);
    }
    (GATED.contains(&name) && map.remove(name).is_some()).then_some(out)
}

/// The lowercase hex SHA-256 of `caps` in its JCS canonical form
/// ([`crate::audit::args::canonical`]): what an approval names to say
/// which declaration was shown.
#[must_use]
pub fn declaration_sha256(caps: &Value) -> String {
    crate::audit::sha256_hex(crate::audit::args::canonical(caps).as_bytes())
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::{
        Added, added, approvable, check_for, declaration_sha256, describe, in_force, narrow,
        net_hosts, pending, validate, version_of, withdrawable, withdrawn,
    };
    use crate::contract::Version;
    use serde_json::json;

    #[test]
    fn describe_names_what_waits_in_words() {
        let p = Added {
            capabilities: vec!["sample".into(), "net".into()],
            hosts: vec!["api.example.com".into(), "b.example.com".into()],
            frames: vec![],
        };
        assert_eq!(
            describe(&p),
            "Claude, the internet (api.example.com, b.example.com)"
        );
        let hosts_only = Added {
            capabilities: vec![],
            hosts: vec!["c.example.com".into()],
            frames: vec![],
        };
        assert_eq!(describe(&hosts_only), "the internet (c.example.com)");
        let frames = Added {
            capabilities: vec!["sample".into()],
            hosts: vec![],
            frames: vec!["8r4m0nay3c5v".into(), "7q3k9mzx2b4t".into()],
        };
        assert_eq!(
            describe(&frames),
            "Claude, other claxen (8r4m0nay3c5v, 7q3k9mzx2b4t)"
        );
        assert_eq!(describe(&Added::default()), "");
    }

    #[test]
    fn accepts_the_contract_declarations() {
        for ok in [
            json!({}),
            json!({"db": {}, "user": {"scopes": ["profile", "email"]}, "artifact": {}}),
            json!({"comments": {"composer_only": true, "customAnchors": true}}),
            json!({"self": {}, "downloads": {}, "assets": {}, "room": {"topics": {"chat": "interact"}}}),
            json!({"db": {"read": ["7q3k9mzx2b4t"], "share": {"read": ["8r4m0nay3c5v"]}}}),
            json!({"net": {"hosts": ["api.example.com", "x-1.example.co.uk"]}}),
            json!({"net": {"hosts": ["*"]}}),
            json!({"net": {"hosts": ["api.example.com", "*"]}}),
            json!({"shell": {}}),
            json!({"frame": {"sites": ["8r4m0nay3c5v"], "share": "*"}}),
            json!({"frame": {"share": ["7q3k9mzx2b4t"]}}),
        ] {
            validate(&ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
    }

    #[test]
    fn version_is_a_reserved_key_of_every_capability() {
        for ok in [
            json!({"db": {"version": "1.2"}}),
            json!({"shell": {"version": "1.0"}}),
            json!({"net": {"version": "2.0", "hosts": ["a.example.com"]}}),
            json!({"widget": {"version": "0.0"}}),
        ] {
            validate(&ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for bad in [
            json!({"db": {"version": 1}}),
            json!({"db": {"version": "1"}}),
            json!({"db": {"version": "v1.0"}}),
            json!({"db": {"version": "01.0"}}),
            json!({"db": {"version": null}}),
            json!({"widget": {"version": ["1.0"]}}),
        ] {
            let e = validate(&bad).unwrap_err();
            assert!(
                matches!(
                    &e,
                    crate::CoreError::Invalid {
                        code: "invalid_capabilities",
                        message,
                    } if message.contains(".version")
                ),
                "{bad}: {e:?}"
            );
        }
        assert_eq!(version_of(&json!({})), Version::FIRST);
        assert_eq!(
            version_of(&json!({"version": "2.3"})),
            Version { major: 2, minor: 3 }
        );
    }

    /// The same cases as apps/clax_app/test/bundle/updater_test.dart
    /// 'addedCapabilities lists a gated capability whose major changes'.
    #[test]
    fn a_gated_capabilitys_new_major_waits_for_approval() {
        let net = |v: &str| json!({"net": {"version": v, "hosts": ["a.com"]}});
        assert_eq!(
            pending(Some(&net("1.0")), &net("2.0")).capabilities,
            vec!["net"]
        );
        assert_eq!(
            pending(Some(&json!({"net": {"hosts": ["a.com"]}})), &net("2.0")).capabilities,
            vec!["net"],
            "no version is 1.0"
        );
        assert!(pending(Some(&net("1.0")), &net("1.3")).is_empty());
        assert!(pending(Some(&net("2.0")), &net("2.0")).is_empty());
        assert!(
            pending(
                Some(&json!({"db": {"version": "1.0"}})),
                &json!({"db": {"version": "2.0"}})
            )
            .is_empty(),
            "db is not gated"
        );
        // A pending major is out of force, as a pending name is.
        assert_eq!(
            in_force(
                Some(&net("1.0")),
                &json!({"db": {"version": "2.0"}, "net": {"version": "2.0", "hosts": ["a.com"]}})
            ),
            json!({"db": {"version": "2.0"}})
        );
        assert_eq!(
            in_force(Some(&net("1.0")), &net("1.3")),
            net("1.3"),
            "the in-force declaration keeps each version as declared"
        );
    }

    #[test]
    fn shell_takes_no_options() {
        let e = validate(&json!({"shell": {"controls": ["fork"]}})).unwrap_err();
        assert!(
            matches!(
                &e,
                crate::CoreError::Invalid {
                    code: "invalid_capabilities",
                    message,
                } if message.contains("capabilities.shell takes no options")
            ),
            "{e:?}"
        );
    }

    #[test]
    fn refuses_malformed_declarations() {
        for bad in [
            json!([]),
            json!({"db": true}),
            json!({"comments": {"composer_only": "yes"}}),
            json!({"user": {"scopes": ["profile", "phone"]}}),
            json!({"user": {"scopes": "profile"}}),
            json!({"db": {"rules": [{"path": "x", "write": "view"}]}}),
            json!({"room": {"topics": {"Bad:topic": "interact"}}}),
            json!({"room": {"topics": {"chat": "view"}}}),
            json!({"room": {"topics": ["chat"]}}),
            json!({"db": {"read": ["not an id"]}}),
            json!({"db": {"share": {"write": ["7q3k9mzx2b4t"]}}}),
            json!({"net": {}}),
            json!({"net": {"hosts": []}}),
            json!({"net": {"hosts": "api.example.com"}}),
            json!({"net": {"hosts": ["https://api.example.com"]}}),
            json!({"net": {"hosts": ["api.example.com:8443"]}}),
            json!({"net": {"hosts": ["*.example.com"]}}),
            json!({"net": {"hosts": ["**"]}}),
            json!({"net": {"hosts": ["*.com"]}}),
            json!({"net": {"hosts": ["API.example.com"]}}),
            json!({"net": {"hosts": ["localhost"]}}),
            json!({"net": {"hosts": ["10.0.0.1"]}}),
            json!({"net": {"hosts": ["[::1]"]}}),
            json!({"net": {"hosts": ["example.com."]}}),
            json!({"net": {"hosts": [7]}}),
            json!({"frame": {"sites": "*"}}),
            json!({"frame": {"sites": ["8r4m0nay3c5v"], "hosts": []}}),
            json!({"frame": {"share": "anyone"}}),
            json!({"frame": {"sites": vec!["8r4m0nay3c5v"; 17]}}),
        ] {
            let e = validate(&bad).unwrap_err();
            assert!(
                matches!(
                    e,
                    crate::CoreError::Invalid {
                        code: "invalid_capabilities",
                        ..
                    }
                ),
                "{bad}: {e:?}"
            );
        }
    }

    #[test]
    fn net_hosts_reads_the_declaration_once_per_host() {
        assert_eq!(net_hosts(&json!({"db": {}})).unwrap(), None);
        assert_eq!(
            net_hosts(
                &json!({"net": {"hosts": ["b.example.com", "a.example.com", "b.example.com"]}})
            )
            .unwrap(),
            Some(vec![
                "b.example.com".to_string(),
                "a.example.com".to_string()
            ])
        );
        let many: Vec<String> = (0..=super::MAX_NET_HOSTS)
            .map(|i| format!("h{i}.example.com"))
            .collect();
        assert!(net_hosts(&json!({"net": {"hosts": many}})).is_err());
    }

    #[test]
    fn added_is_the_clax_apps_rule() {
        // apps/clax_app/test/bundle/updater_test.dart 'addedCapabilities lists new capabilities and hosts'
        let d = added(
            &json!({"db": {}, "net": {"hosts": ["a.com"]}}),
            &json!({"db": {}, "notify": {}, "net": {"hosts": ["a.com", "b.com"]}}),
        );
        assert_eq!(d.capabilities, vec!["notify"]);
        assert_eq!(d.hosts, vec!["b.com"]);
        let first = added(&json!({}), &json!({"net": {"hosts": ["a.com"]}}));
        assert_eq!(
            (first.capabilities, first.hosts),
            (vec!["net".to_string()], vec!["a.com".to_string()])
        );
    }

    #[test]
    fn pending_keeps_what_reaches_past_the_page() {
        let p = pending(
            None,
            &json!({"db": {}, "comments": {}, "user": {}, "sample": {}, "shell": {}}),
        );
        assert_eq!(p.capabilities, vec!["sample", "shell"]);
        assert!(
            pending(
                Some(&json!({"sample": {}})),
                &json!({"sample": {}, "db": {}})
            )
            .is_empty()
        );
    }

    #[test]
    fn in_force_is_the_approved_declaration_on_gated_names() {
        let approved = json!({"net": {"hosts": ["a.com"]}});
        let next = json!({"db": {}, "sample": {}, "net": {"hosts": ["a.com", "b.com"]}});
        assert_eq!(
            in_force(Some(&approved), &next),
            json!({"db": {}, "net": {"hosts": ["a.com"]}})
        );
        assert_eq!(
            in_force(None, &json!({"net": {"hosts": ["a.com"]}, "db": {}})),
            json!({"db": {}})
        );
        // A host the next version drops is not in force, whatever was approved.
        assert_eq!(
            in_force(
                Some(&json!({"net": {"hosts": ["a.com", "b.com"]}})),
                &json!({"net": {"hosts": ["b.com"]}})
            ),
            json!({"net": {"hosts": ["b.com"]}})
        );
    }

    #[test]
    fn narrow_keeps_what_the_next_declaration_still_declares() {
        let approved =
            json!({"db": {}, "sample": {}, "shell": {}, "net": {"hosts": ["a.com", "b.com"]}});
        assert_eq!(
            narrow(
                &approved,
                &json!({"sample": {}, "net": {"hosts": ["b.com", "c.com"]}})
            ),
            json!({"db": {}, "sample": {}, "net": {"hosts": ["b.com"]}})
        );
        assert_eq!(
            narrow(&approved, &json!({"net": {"hosts": ["c.com"]}})),
            json!({"db": {}})
        );
        assert_eq!(narrow(&approved, &json!(null)), json!({"db": {}}));
        assert_eq!(narrow(&approved, &approved), approved);
    }

    #[test]
    fn the_declaration_hash_ignores_key_order() {
        let a: serde_json::Value =
            serde_json::from_str(r#"{"net":{"hosts":["a.com"]},"db":{}}"#).unwrap();
        let b: serde_json::Value =
            serde_json::from_str(r#"{"db":{},"net":{"hosts":["a.com"]}}"#).unwrap();
        assert_eq!(declaration_sha256(&a), declaration_sha256(&b));
        assert_eq!(declaration_sha256(&a).len(), 64);
        assert_ne!(declaration_sha256(&a), declaration_sha256(&json!({})));
    }

    const B: &str = "8r4m0nay3c5v";
    const C: &str = "7q3k9mzx2b4t";
    const D: &str = "5n2p8wqr3k7m";

    #[test]
    fn check_for_refuses_a_list_naming_its_own_artifact() {
        for caps in [
            json!({"db": {"read": [B]}}),
            json!({"frame": {"sites": [B]}}),
            json!({"frame": {"share": [C, B]}}),
        ] {
            validate(&caps).unwrap();
            assert!(check_for(&caps, B).is_err(), "{caps}");
            check_for(&caps, D).unwrap();
        }
    }

    #[test]
    fn frame_sites_wait_one_by_one_and_share_never_waits() {
        let decl = json!({"db": {}, "frame": {"sites": [B, C], "share": "*"}});
        let p = pending(None, &decl);
        assert_eq!(p.capabilities, Vec::<String>::new(), "frame is not GATED");
        assert_eq!(p.frames, vec![B, C]);
        assert_eq!(
            in_force(None, &decl),
            json!({"db": {}, "frame": {"share": "*"}}),
            "share is active unapproved; no site is"
        );
        assert!(pending(None, &json!({"frame": {"share": [B]}})).is_empty());
        assert_eq!(
            in_force(None, &json!({"frame": {"sites": [B]}})),
            json!({}),
            "frame goes when nothing but a cut list was in it"
        );
        // Approved B; the next version adds D: only D waits.
        let approved = json!({"frame": {"sites": [B]}});
        let next = json!({"frame": {"sites": [B, D]}});
        assert_eq!(pending(Some(&approved), &next).frames, vec![D]);
        assert_eq!(
            in_force(Some(&approved), &next),
            json!({"frame": {"sites": [B]}})
        );
        assert_eq!(
            in_force(Some(&approved), &approved),
            approved,
            "once approved, as declared"
        );
        // A `frame` stored before it was validated: the site policy
        // (crate::frame::frame_sites) reads no site of it, so none waits and
        // none can be approved.
        for malformed in [
            json!({"frame": {"sites": [B], "embed": 1}}),
            json!({"frame": {"sites": ["nope"]}}),
            json!({"frame": {"sites": [B, "nope"], "share": [C]}}),
        ] {
            assert!(pending(None, &malformed).is_empty(), "{malformed}");
            for shown in [vec![B.to_string()], vec!["nope".to_string()]] {
                assert!(
                    approvable(None, &malformed, &shown).is_err(),
                    "{malformed} {shown:?}"
                );
            }
            let approved = approvable(None, &malformed, &[]).unwrap();
            assert!(
                crate::frame::frame_sites(&in_force(Some(&approved), &malformed)).is_empty(),
                "{malformed}"
            );
            assert!(
                crate::frame::frame_sites(&in_force(Some(&malformed), &malformed)).is_empty(),
                "{malformed}"
            );
        }
    }

    #[test]
    fn a_new_frame_major_makes_every_site_wait() {
        let v = |ver: &str, sites: &[&str]| json!({"frame": {"version": ver, "sites": sites}});
        let p = pending(Some(&v("1.0", &[B])), &v("2.0", &[B, C]));
        assert_eq!((p.capabilities, p.frames), (vec![], strings(&[B, C])));
        assert_eq!(
            in_force(Some(&v("1.0", &[B])), &v("2.0", &[B])),
            json!({}),
            "no site of another major is active"
        );
        assert!(pending(Some(&v("1.0", &[B])), &v("1.4", &[B])).is_empty());
        assert!(
            pending(Some(&json!({"frame": {"sites": [B]}})), &v("1.2", &[B])).is_empty(),
            "no version is 1.0"
        );
    }

    #[test]
    fn narrow_drops_the_sites_a_version_drops() {
        let approved = json!({"frame": {"version": "1.0", "sites": [B, C], "share": [D]}});
        assert_eq!(
            narrow(&approved, &json!({"frame": {"sites": [C]}})),
            json!({"frame": {"version": "1.0", "sites": [C], "share": [D]}})
        );
        assert_eq!(
            narrow(
                &json!({"frame": {"version": "1.0", "sites": [B]}}),
                &json!({})
            ),
            json!({}),
            "frame goes with its last site"
        );
        assert_eq!(
            narrow(&approved, &json!({})),
            json!({"frame": {"version": "1.0", "share": [D]}})
        );
        // Dropped, then declared again: the site waits again.
        let n = narrow(&json!({"frame": {"sites": [B]}}), &json!({}));
        assert_eq!(
            pending(Some(&n), &json!({"frame": {"sites": [B]}})).frames,
            vec![B]
        );
    }

    #[test]
    fn net_goes_with_its_last_host_and_frame_stays_with_its_share() {
        let approved = json!({"net": {"hosts": ["a.com"]}});
        let next = json!({"net": {"hosts": ["b.com"], "x": 1}});
        assert_eq!(
            in_force(Some(&approved), &next),
            json!({}),
            "no approved host: no net, whatever else it holds"
        );
        assert_eq!(narrow(&approved, &next), json!({}));
        assert_eq!(
            narrow(&json!({"net": {"hosts": ["a.com"], "x": 1}}), &next),
            json!({})
        );
        let framed = json!({"frame": {"sites": [B], "share": [C]}});
        let next = json!({"frame": {"sites": [D], "share": [C]}});
        assert_eq!(
            in_force(Some(&framed), &next),
            json!({"frame": {"share": [C]}})
        );
        assert_eq!(narrow(&framed, &next), json!({"frame": {"share": [C]}}));
    }

    #[test]
    fn an_approval_covers_only_the_frame_sites_shown() {
        let next = json!({"net": {"hosts": ["a.com"]}, "frame": {"sites": [B, C], "share": "*"}});
        assert_eq!(
            approvable(None, &next, &[]).unwrap(),
            json!({"net": {"hosts": ["a.com"]}, "frame": {"share": "*"}}),
            "nothing shown: no site, the rest as declared"
        );
        assert_eq!(
            approvable(None, &next, &strings(&[C])).unwrap(),
            json!({"net": {"hosts": ["a.com"]}, "frame": {"sites": [C], "share": "*"}})
        );
        assert_eq!(
            approvable(None, &next, &strings(&[C, B])).unwrap(),
            next,
            "in the declaration's order"
        );
        // B approved before and still declared stays approved, unshown.
        let before = json!({"frame": {"sites": [B]}});
        let next = json!({"frame": {"sites": [B, C]}});
        let a = approvable(Some(&before), &next, &[]).unwrap();
        assert_eq!(a, json!({"frame": {"sites": [B]}}));
        assert_eq!(pending(Some(&a), &next).frames, vec![C]);
        assert_eq!(
            approvable(None, &json!({"frame": {"sites": [B]}}), &[]).unwrap(),
            json!({}),
            "frame goes when nothing but its cut list was in it"
        );
        // Another major: what was approved counts for nothing.
        let v2 = json!({"frame": {"version": "2.0", "sites": [B]}});
        assert_eq!(
            approvable(Some(&before), &v2, &[]).unwrap(),
            json!({}),
            "only a version is left"
        );
        for stray in [D, "not-an-id"] {
            let e = approvable(None, &next, &strings(&[B, stray])).unwrap_err();
            assert!(
                matches!(
                    e,
                    crate::CoreError::Invalid {
                        code: "invalid_args",
                        ..
                    }
                ),
                "{e}"
            );
            assert!(e.to_string().contains(stray), "{e}");
        }
    }

    #[test]
    fn frame_is_withdrawable_and_db_is_not() {
        assert!(withdrawable("frame") && withdrawable("net") && withdrawable("shell"));
        assert!(!withdrawable("db") && !withdrawable("comments"));
    }

    #[test]
    fn withdrawing_frame_takes_out_only_its_approved_sites() {
        let both = json!({"db": {}, "frame": {"version": "1.0", "sites": [B], "share": [C]}});
        assert_eq!(
            withdrawn(&both, "frame"),
            Some(json!({"db": {}, "frame": {"version": "1.0", "share": [C]}})),
            "share stays as approved"
        );
        assert_eq!(
            withdrawn(&json!({"frame": {"version": "1.0", "sites": [B]}}), "frame"),
            Some(json!({})),
            "frame goes when nothing but its version is left"
        );
        for nothing_approved in [
            json!({"frame": {"share": "*"}}),
            json!({"frame": {"share": [C]}}),
            json!({"frame": {}}),
            json!({"net": {"hosts": ["api.example.com"]}}),
            json!({}),
        ] {
            assert_eq!(
                withdrawn(&nothing_approved, "frame"),
                None,
                "{nothing_approved}"
            );
        }
        let net = json!({"net": {"hosts": ["api.example.com"]}, "db": {}});
        assert_eq!(withdrawn(&net, "net"), Some(json!({"db": {}})));
        assert_eq!(withdrawn(&net, "shell"), None);
        assert_eq!(withdrawn(&net, "db"), None, "db is not withdrawable");
    }

    fn strings(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn in_force_of_a_declaration_that_is_not_an_object_is_empty() {
        for next in [json!(null), json!([]), json!("net"), json!(7)] {
            assert_eq!(
                in_force(Some(&json!({"net": {}})), &next),
                json!({}),
                "{next}"
            );
        }
    }
}
