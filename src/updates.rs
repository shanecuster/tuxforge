//! Pending updates: repo packages, AUR, Flatpak and firmware. **Report only**: tuxforge
//! never installs, downloads or syncs anything into the system.
//!
//! | Source   | Command                          | Notes |
//! | -------- | -------------------------------- | ----- |
//! | Repo     | depends on the package manager   | See [`Manager::check`]. Each works from a private copy of the package lists, so the system's own are never touched: `checkupdates` for pacman, or `apt-get`, `dnf` and `zypper` with their own cache folders. |
//! | AUR      | `paru -Qua`, else `yay -Qua`     | Asks the AUR for newer versions of foreign packages. pacman systems only. |
//! | Flatpak  | `flatpak remote-ls --updates`    | Apps and runtimes with newer versions on their remote. |
//! | Firmware | `fwupdmgr get-updates --json`    | Only devices whose vendors publish to LVFS. "not available" without fwupd. |
//!
//! Every check contacts the network, so each runs in its own background task and the
//! screen never waits. Each result is kept in `~/.cache/tuxforge/updates-<source>.json`
//! with the time it was checked, so a restart shows the last answer (and its age) at once
//! instead of checking again. Commands run with no input (`stdin` closed) so a tool that
//! wants to ask a question fails instead of hanging, and with `LC_ALL=C` so their output is
//! in the English the parsers expect.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::sw::manager::{Manager, on_path};

/// Where updates come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The distro's repos.
    Repo,
    /// The AUR.
    Aur,
    /// Flatpak remotes.
    Flatpak,
    /// Device firmware via fwupd.
    Firmware,
}

impl Source {
    /// Every source, in display order.
    pub const ALL: [Source; 4] = [Source::Repo, Source::Aur, Source::Flatpak, Source::Firmware];

    /// A short name for files and labels.
    pub fn key(self) -> &'static str {
        match self {
            Source::Repo => "repo",
            Source::Aur => "aur",
            Source::Flatpak => "flatpak",
            Source::Firmware => "firmware",
        }
    }

    /// Whether this source has anything to do with this system, so its card is worth
    /// showing. Firmware always is: any PC may have some, and without fwupd the card says how
    /// to install it.
    pub fn applies(self) -> bool {
        match self {
            Source::Repo => Manager::current().is_some(),
            Source::Aur => Manager::current() == Some(Manager::Pacman),
            Source::Flatpak => on_path("flatpak"),
            Source::Firmware => true,
        }
    }

    /// The package that provides this source's check, where one is all it takes.
    pub fn provider(self, manager: Manager) -> Option<&'static str> {
        match self {
            Source::Repo if manager == Manager::Pacman => Some("pacman-contrib"),
            Source::Firmware => Some("fwupd"),
            _ => None,
        }
    }

    /// The source's place in [`Source::ALL`].
    pub fn index(self) -> usize {
        self as usize
    }
}

/// One pending update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// The package, app or device.
    pub name: String,
    /// The installed version, when the tool says.
    pub old: Option<String>,
    /// The version on offer.
    pub new: String,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The check ran; these updates are pending (empty = up to date).
    Updates(Vec<Update>),
    /// The tool for this source isn't installed; the text says what's needed.
    Unavailable(String),
    /// The check ran and failed (no network, a mirror down); the text is the reason.
    Failed(String),
}

/// One finished check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// When it finished, in seconds since 1970.
    pub checked_at: u64,
    /// What it found.
    pub outcome: Outcome,
}

/// Runs the check for `source` and saves the result to the cache. Slow (network): run it
/// in a background task.
pub fn check(source: Source) -> Check {
    let outcome = match source {
        Source::Repo => match Manager::current() {
            Some(manager) => manager.check(),
            None => Outcome::Unavailable("no supported package manager".into()),
        },
        Source::Aur => check_aur(),
        Source::Flatpak => check_flatpak(),
        Source::Firmware => check_firmware(),
    };
    let check = Check {
        checked_at: now(),
        outcome,
    };
    // A cache that can't be written only costs a re-check next start.
    let _ = save(&cache_path(source), &check);
    check
}

/// Seconds since 1970, now.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How a command ended: its exit code (None if killed), stdout and stderr. `None` when the
/// program isn't installed.
pub(crate) fn run(program: &str, args: &[&str]) -> Option<(Option<i32>, String, String)> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some((
        out.status.code(),
        strip_ansi(&String::from_utf8_lossy(&out.stdout)),
        strip_ansi(&String::from_utf8_lossy(&out.stderr)),
    ))
}

/// The last non-empty line of `text`, as a short reason for a failure.
pub(crate) fn reason(text: &str, fallback: &str) -> String {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(fallback)
        .trim_start_matches("==> ")
        .trim_start_matches("error: ")
        .to_string()
}

/// `paru -Qua` (or `yay -Qua`): exit 0 with updates. Both exit 1 when there are none, so
/// a 1 with an error message on stderr counts as a failure, and without one as up to date.
fn check_aur() -> Outcome {
    let result = run("paru", &["-Qua"]).or_else(|| run("yay", &["-Qua"]));
    let Some((code, out, err)) = result else {
        return Outcome::Unavailable("needs paru or yay".into());
    };
    let failed = err.to_lowercase().contains("error");
    match code {
        Some(0) => Outcome::Updates(parse_arrows(&out)),
        Some(1) if !failed => Outcome::Updates(Vec::new()),
        _ => Outcome::Failed(reason(&err, "AUR check failed")),
    }
}

/// Parses "name old -> new" lines (checkupdates, paru, yay). Trailing notes like
/// "[ignored]" are dropped.
pub(crate) fn parse_arrows(text: &str) -> Vec<Update> {
    text.lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                [name, old, "->", new, ..] => Some(Update {
                    name: name.to_string(),
                    old: Some(old.to_string()),
                    new: new.to_string(),
                }),
                _ => None,
            }
        })
        .collect()
}

/// `flatpak remote-ls --updates`: one tab-separated line per app or runtime.
fn check_flatpak() -> Outcome {
    let Some((code, out, err)) = run(
        "flatpak",
        &[
            "remote-ls",
            "--updates",
            "--columns=name,application,version,branch",
        ],
    ) else {
        return Outcome::Unavailable("flatpak isn't installed".into());
    };
    if code != Some(0) {
        return Outcome::Failed(reason(&err, "flatpak check failed"));
    }
    Outcome::Updates(parse_flatpak(&out))
}

/// Parses `name<TAB>app id<TAB>version<TAB>branch` lines. The display name falls back to
/// the ID; the version to the branch (runtimes often have no version).
fn parse_flatpak(text: &str) -> Vec<Update> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t').map(str::trim);
            let name = f.next().unwrap_or("");
            let id = f.next().filter(|s| !s.is_empty())?;
            let version = f.next().unwrap_or("");
            let branch = f.next().unwrap_or("");
            Some(Update {
                name: if name.is_empty() { id } else { name }.to_string(),
                old: None,
                new: if version.is_empty() { branch } else { version }.to_string(),
            })
        })
        .collect()
}

/// `fwupdmgr get-updates --json`. With nothing to update it may print a plain message and
/// exit 2 instead of JSON, which counts as up to date.
fn check_firmware() -> Outcome {
    let Some((code, out, err)) = run("fwupdmgr", &["get-updates", "--json"]) else {
        return Outcome::Unavailable("fwupd isn't installed".into());
    };
    if let Some(list) = parse_fwupd(&out) {
        return Outcome::Updates(list);
    }
    let text = format!("{out}\n{err}").to_lowercase();
    if code == Some(2) || text.contains("no updat") || text.contains("no upgrades") {
        Outcome::Updates(Vec::new())
    } else {
        Outcome::Failed(reason(&err, "fwupdmgr failed"))
    }
}

/// Parses fwupd's JSON: `{"Devices": [{"Name", "Version", "Releases": [{"Version"}]}]}`.
/// The first release is the newest on offer. `None` when it isn't that JSON.
fn parse_fwupd(json: &str) -> Option<Vec<Update>> {
    let root: Value = serde_json::from_str(json).ok()?;
    let devices = root.get("Devices")?.as_array()?;
    Some(
        devices
            .iter()
            .filter_map(|d| {
                let release = d.get("Releases")?.as_array()?.first()?;
                Some(Update {
                    name: d.get("Name")?.as_str()?.to_string(),
                    old: d.get("Version").and_then(Value::as_str).map(String::from),
                    new: release.get("Version")?.as_str()?.to_string(),
                })
            })
            .collect(),
    )
}

/// Removes terminal colour codes (`ESC [ ... m`), which some helpers print even to a pipe.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // Skip to the end of the escape sequence (a letter).
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// The cache.
// ---------------------------------------------------------------------------------------

/// The cache file for `source`.
pub fn cache_path(source: Source) -> PathBuf {
    crate::config::cache_dir().join(format!("updates-{}.json", source.key()))
}

/// Reads a cached check; `None` when missing or unreadable.
pub fn load(path: &std::path::Path) -> Option<Check> {
    from_json(&serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?)
}

/// Writes a check to `path`, via a temporary file so a crash never leaves half a file.
fn save(path: &std::path::Path, check: &Check) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, to_json(check).to_string())?;
    std::fs::rename(tmp, path)
}

/// A check as JSON: `{"checked_at", "outcome": "updates"|"unavailable"|"failed",
/// "message", "updates": [{"name", "old", "new"}]}`.
fn to_json(check: &Check) -> Value {
    let (kind, message, updates) = match &check.outcome {
        Outcome::Updates(list) => ("updates", "", list.as_slice()),
        Outcome::Unavailable(m) => ("unavailable", m.as_str(), &[][..]),
        Outcome::Failed(m) => ("failed", m.as_str(), &[][..]),
    };
    json!({
        "checked_at": check.checked_at,
        "outcome": kind,
        "message": message,
        "updates": updates
            .iter()
            .map(|u| json!({"name": u.name, "old": u.old, "new": u.new}))
            .collect::<Vec<_>>(),
    })
}

/// The reverse of [`to_json`].
fn from_json(v: &Value) -> Option<Check> {
    let message = v
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let outcome = match v.get("outcome")?.as_str()? {
        "updates" => Outcome::Updates(
            v.get("updates")?
                .as_array()?
                .iter()
                .filter_map(|u| {
                    Some(Update {
                        name: u.get("name")?.as_str()?.to_string(),
                        old: u.get("old").and_then(Value::as_str).map(String::from),
                        new: u.get("new")?.as_str()?.to_string(),
                    })
                })
                .collect(),
        ),
        "unavailable" => Outcome::Unavailable(message),
        "failed" => Outcome::Failed(message),
        _ => return None,
    };
    Some(Check {
        checked_at: v.get("checked_at")?.as_u64()?,
        outcome,
    })
}

/// Why the kernel now running isn't the one it should be, or `None` when it is, in words that
/// follow "Reboot needed".
///
/// pacman replaces the running kernel's modules, so their folder is gone. The others install
/// the new kernel beside it, so a newer folder of the same kind is there. Debian and Ubuntu
/// also leave a note when any upgrade wants a reboot.
pub fn reboot_needed() -> Option<String> {
    let running = crate::facts::kernel()?;
    let folders = std::fs::read_dir("/usr/lib/modules").ok();
    let installed: Vec<String> = folders
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().join("kernel").is_dir() || f.file_name() == running.as_str())
        .map(|f| f.file_name().to_string_lossy().into_owned())
        .collect();
    // On pacman systems, kernels side by side are different ones, not newer ones.
    let side_by_side = Manager::current().is_some_and(|m| m != Manager::Pacman);
    kernel_replaced(&running, &installed, side_by_side).or_else(|| {
        std::path::Path::new("/run/reboot-required")
            .exists()
            .then(|| "an upgrade asked for it".into())
    })
}

/// The kernel half of [`reboot_needed`], given the releases with a modules folder.
fn kernel_replaced(running: &str, installed: &[String], side_by_side: bool) -> Option<String> {
    if side_by_side {
        let newest = installed
            .iter()
            .filter(|k| flavour(k) == flavour(running))
            .max_by_key(|k| numbers(k))?;
        return (numbers(newest) > numbers(running))
            .then(|| format!("{newest} is installed, {running} is running"));
    }
    // Only judge on systems that keep modules there at all.
    let gone = !installed.is_empty() && !installed.iter().any(|k| k == running);
    gone.then(|| format!("an upgrade replaced the running kernel {running}"))
}

/// What kind of kernel a release is: "generic" in "6.8.0-45-generic", empty for Fedora's
/// "6.17.1-300.fc43.x86_64", whose last part starts with a number.
fn flavour(release: &str) -> &str {
    let last = release.rsplit('-').next().unwrap_or("");
    if last.starts_with(|c: char| c.is_ascii_digit()) {
        ""
    } else {
        last
    }
}

/// The numbers in a release, for comparing two of the same kind.
fn numbers(release: &str) -> Vec<u64> {
    release
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_lines_from_checkupdates_and_paru() {
        let list = parse_arrows(
            "brave-bin 1:1.101.67-1 -> 1:1.101.68-1\nfoo 1.0-1 -> 1.1-1 [ignored]\njunk line\n",
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "brave-bin");
        assert_eq!(list[0].old.as_deref(), Some("1:1.101.67-1"));
        assert_eq!(list[1].new, "1.1-1");
    }

    #[test]
    fn flatpak_lines() {
        let list = parse_flatpak(
            "Firefox\torg.mozilla.firefox\t146.0\tstable\n\torg.gnome.Platform\t\t49\n",
        );
        assert_eq!(list[0].name, "Firefox");
        assert_eq!(list[0].new, "146.0");
        // No name or version: the ID and branch stand in.
        assert_eq!(list[1].name, "org.gnome.Platform");
        assert_eq!(list[1].new, "49");
    }

    #[test]
    fn fwupd_json() {
        let json = r#"{"Devices":[{"Name":"System Firmware","Version":"1.2",
            "Releases":[{"Version":"1.4"},{"Version":"1.3"}]},
            {"Name":"No releases","Version":"9"}]}"#;
        let list = parse_fwupd(json).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].old.as_deref(), Some("1.2"));
        assert_eq!(list[0].new, "1.4");
        assert!(parse_fwupd("No updatable devices").is_none());
    }

    #[test]
    fn colour_codes_are_removed_and_reasons_are_short() {
        assert_eq!(strip_ansi("\u{1b}[1;32mvim\u{1b}[0m 1"), "vim 1");
        assert_eq!(
            reason("ok\nerror: failed to sync\n\n", "x"),
            "failed to sync"
        );
        assert_eq!(reason("", "fallback"), "fallback");
    }

    #[test]
    fn a_newer_or_missing_kernel_needs_a_reboot() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        // pacman: gone is replaced; another kernel beside it is just another kernel.
        let arch = |running, names: &[&str]| kernel_replaced(running, &list(names), false);
        assert_eq!(arch("7.4.0-1-x", &["7.4.0-1-x", "7.5.0-1-x"]), None);
        assert!(arch("7.4.0-1-x", &["7.4.0-2-x"]).is_some());
        assert_eq!(arch("7.4.0-1-x", &[]), None);
        // The rest: a newer one of the same kind, comparing numbers rather than text.
        let other = |running, names: &[&str]| kernel_replaced(running, &list(names), true);
        let both = ["6.8.0-9-generic", "6.8.0-45-generic", "6.11.0-1-lowlatency"];
        assert_eq!(
            other("6.8.0-9-generic", &both).unwrap(),
            "6.8.0-45-generic is installed, 6.8.0-9-generic is running"
        );
        assert_eq!(other("6.8.0-45-generic", &both), None);
        let fedora = ["6.17.1-300.fc43.x86_64", "6.17.10-300.fc43.x86_64"];
        assert!(other(fedora[0], &fedora).is_some());
        assert_eq!(other(fedora[1], &fedora), None);
        // A container shows the host's kernel and has no modules of its own.
        assert_eq!(other("7.4.0-1-x", &[]), None);
    }

    #[test]
    fn cache_round_trips() {
        let dir = std::env::temp_dir().join(format!("tuxforge-upd-{}", std::process::id()));
        let path = dir.join("updates-repo.json");
        for outcome in [
            Outcome::Updates(vec![Update {
                name: "vim".into(),
                old: Some("1".into()),
                new: "2".into(),
            }]),
            Outcome::Unavailable("needs x".into()),
            Outcome::Failed("no network".into()),
        ] {
            let check = Check {
                checked_at: 1_700_000_000,
                outcome,
            };
            save(&path, &check).unwrap();
            assert_eq!(load(&path), Some(check));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
