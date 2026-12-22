//! The plugins' launcher, as this binary hands it out: pinning this version.

use std::sync::LazyLock;

/// `scripts/ensure-clax.sh`: each plugin carries a copy.
const SOURCE: &str = include_str!("../../../scripts/ensure-clax.sh");

/// The launcher ([`own_pin`]), which `clax doctor --agent` checks the
/// installed ones against.
pub fn launcher() -> &'static str {
    static LAUNCHER: LazyLock<String> = LazyLock::new(|| own_pin(SOURCE));
    &LAUNCHER
}

/// `text`, a launcher, pinning this binary's version. A release is built
/// before it can be pinned, so its sources still pin the release before it;
/// the launcher then gets this version and no checksums, which exist only
/// once the release is built. One that pins this version is unchanged.
pub fn own_pin(text: &str) -> String {
    pinning(text, env!("CARGO_PKG_VERSION"))
}

fn pinning(text: &str, version: &str) -> String {
    let pin = format!("PINNED_VERSION=\"{version}\"");
    if text.lines().any(|l| l == pin) {
        return text.to_string();
    }
    text.lines()
        .map(|l| match l.split_once("=\"") {
            Some(("PINNED_VERSION", _)) => format!("{pin}\n"),
            Some((name, _)) if name.starts_with("SHA256_") => format!("{name}=\"\"\n"),
            _ => format!("{l}\n"),
        })
        .collect()
}

#[cfg(test)]
#[warn(clippy::disallowed_methods)]
mod tests {
    use super::*;

    const OLD: &str = "#!/bin/sh\nCLAX_VERSION=\"0.13.1\"\nPINNED_VERSION=\"0.13.0\"\nSHA256_A=\"aa\"\nSHA256_B=\"bb\"\necho \"$SHA256_A\"\n";

    #[test]
    fn a_launcher_pinning_another_release_pins_this_one_without_its_checksums() {
        let own = "#!/bin/sh\nCLAX_VERSION=\"0.13.1\"\nPINNED_VERSION=\"0.13.1\"\nSHA256_A=\"\"\nSHA256_B=\"\"\necho \"$SHA256_A\"\n";
        assert_eq!(pinning(OLD, "0.13.1"), own);
        let none = OLD.replace("0.13.0", "");
        assert_eq!(pinning(&none, "0.13.1"), own, "one that pins nothing");
    }

    #[test]
    fn a_launcher_pinning_this_version_keeps_its_checksums() {
        assert_eq!(pinning(OLD, "0.13.0"), OLD);
    }

    /// What a release build must hold: neither the launcher nor a plugin's
    /// copy pins another version, whatever the checkout pins.
    #[test]
    fn every_launcher_in_the_binary_pins_its_version() {
        let mut launchers = vec![("the launcher".to_string(), launcher().to_string())];
        for (path, data) in crate::plugin_files() {
            if path.ends_with("/ensure-clax.sh") {
                launchers.push((path, String::from_utf8(data).unwrap()));
            }
        }
        assert_eq!(launchers.len(), 7, "one per plugin, and the launcher");
        for (path, text) in launchers {
            let pins: Vec<&str> = text
                .lines()
                .filter(|l| l.starts_with("PINNED_VERSION="))
                .collect();
            let want = concat!("PINNED_VERSION=\"", env!("CARGO_PKG_VERSION"), "\"");
            assert_eq!(pins, [want], "{path}");
            assert_eq!(text, launcher(), "{path}");
        }
    }
}
