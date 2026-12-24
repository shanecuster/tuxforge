//! Fedora and other dnf systems.
//!
//! dnf keeps a normal user's package lists in `~/.cache/libdnf5`, so an update check never
//! touches the system's. Everything else here reads the installed packages and dnf's
//! history, both readable without root.

use std::collections::HashMap;

use super::manager::{self, Day, History, Install, Package, Upgrade};
use super::rpm;
use crate::updates::{Outcome, Update, reason, run};

/// The fields asked of `dnf repoquery`, separated by tabs: name, version, size, why it was
/// installed, its repo, and the description.
const FORMAT: &str = "%{name}\t%{evr}\t%{installsize}\t%{reason}\t%{from_repo}\t%{summary}\n";

/// Every installed package. `-C` keeps dnf off the network.
pub fn installed() -> Option<Vec<Package>> {
    let args = ["-q", "-C", "repoquery", "--installed", "--qf", FORMAT];
    let (code, out, _) = run("dnf", &args)?;
    let list = parse_installed(&out);
    (code == Some(0) && !list.is_empty()).then_some(list)
}

/// Parses `dnf repoquery` output in [`FORMAT`].
fn parse_installed(text: &str) -> Vec<Package> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(6, '\t').collect();
            let [name, version, size, reason, repo, summary] = f[..] else {
                return None;
            };
            (name != "gpg-pubkey").then(|| Package {
                name: name.to_string(),
                version: version.to_string(),
                description: summary.to_string(),
                size: size.parse().unwrap_or(0),
                // "Dependency" and "Weak Dependency", against "User", "Group" and others.
                explicit: !reason.to_lowercase().contains("dependency"),
                repo: repo_name(repo),
            })
        })
        .collect()
}

/// A repo's name as shown. A package put in with `rpm -i` has none, one from a file has
/// "@commandline", and those that came with the installation image have a long ID.
fn repo_name(repo: &str) -> Option<String> {
    let id = repo.len() == 32 && repo.chars().all(|c| c.is_ascii_hexdigit());
    match repo.trim() {
        "" | "<unknown>" | "(none)" | "@commandline" | "@System" => None,
        _ if id => Some("install image".into()),
        other => Some(other.to_string()),
    }
}

/// `dnf repoquery --unneeded`: dependencies nothing needs.
pub fn orphans() -> Option<Vec<String>> {
    let args = [
        "-q",
        "-C",
        "repoquery",
        "--installed",
        "--unneeded",
        "--qf",
        "%{name}\n",
    ];
    let (code, out, _) = run("dnf", &args)?;
    (code == Some(0)).then(|| {
        out.lines()
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect()
    })
}

/// `dnf check-upgrade`: exit 100 with updates, 0 with none, anything else is a failure.
///
/// Repos may be marked "skip if unavailable", and then dnf carries on without them and still
/// exits 0 or 100. That counts as a failure too, since the list may be missing something;
/// [`skipped`] finds it in dnf's progress messages (so no `-q`, which hides them).
pub fn check() -> Outcome {
    let Some((code, out, err)) = run("dnf", &["--refresh", "check-upgrade"]) else {
        return Outcome::Unavailable("needs dnf".into());
    };
    if let Some(why) = skipped(&err) {
        return Outcome::Failed(why);
    }
    match code {
        Some(0 | 100) => {
            // The installed versions, to show what each update replaces.
            let old: HashMap<String, String> = rpm::all()
                .unwrap_or_default()
                .into_iter()
                .map(|r| (format!("{}.{}", r.package.name, r.arch), r.package.version))
                .collect();
            Outcome::Updates(parse_check(&out, &old))
        }
        _ => {
            let cause = err.lines().find(|l| l.starts_with("Failed to"));
            Outcome::Failed(reason(cause.unwrap_or(&err), "dnf check-upgrade failed"))
        }
    }
}

/// The repo dnf left out because it couldn't be reached. Its progress line stops short of
/// 100%, with ">>>" errors below:
/// ```text
///  Fedora 43 - x86_64     100% |  29.2 KiB/s |  22.2 KiB |  00m01s
///  My repo                ???% |   0.0   B/s |   0.0   B |  00m00s
/// >>> Curl error (7): Could not connect to server for http://...
/// ```
/// An error alone isn't enough: dnf also reports a mirror that failed before the next one
/// worked. Older dnf says "Ignoring repositories: my-repo" instead.
fn skipped(err: &str) -> Option<String> {
    if let Some((_, repos)) = err.split_once("Ignoring repositories: ") {
        return Some(format!("couldn't reach {}", repos.lines().next()?));
    }
    if !err.lines().any(|l| l.starts_with(">>>")) {
        return None;
    }
    err.lines()
        .filter(|l| !l.starts_with(">>>"))
        .filter_map(|l| l.split_once("% |")?.0.rsplit_once(' '))
        .find(|(_, percent)| *percent != "100")
        .map(|(repo, _)| format!("couldn't reach the repo \"{}\"", repo.trim()))
}

/// Parses "vim-minimal.x86_64  2:9.2-3.fc43  updates" lines, with installed versions from
/// `old` ("name.arch" to version). The section on obsoleted packages at the end repeats
/// some, so it is left out.
fn parse_check(text: &str, old: &HashMap<String, String>) -> Vec<Update> {
    text.lines()
        .take_while(|l| !l.to_lowercase().starts_with("obsoleting"))
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let [package, new, _repo] = words[..] else {
                return None;
            };
            let (name, _arch) = package.rsplit_once('.')?;
            Some(Update {
                name: name.to_string(),
                old: old.get(package).cloned(),
                new: new.to_string(),
            })
        })
        .collect()
}

/// Every transaction in dnf's history. `None` when there are none, or in dnf 4's layout.
pub fn history() -> Option<History> {
    let (code, out, _) = run("dnf", &["history", "info", "1..last"])?;
    let history = parse_history(&out);
    let empty = history.installs.is_empty() && history.upgrades.is_empty();
    (code == Some(0) && !empty).then_some(history)
}

/// Parses `dnf history info`: one block per transaction, newest first, with "Begin time" and
/// "Description" (the command) lines and then a table of packages. An upgrade is a row with
/// the new version ("Upgrade") and another with the old one ("Replaced").
fn parse_history(text: &str) -> History {
    let mut history = History::default();
    // Oldest first.
    let blocks: Vec<&str> = text.split("Transaction ID ").skip(1).collect();
    for block in blocks.iter().rev() {
        let field = |name: &str| {
            block
                .lines()
                .find_map(|l| Some(l.strip_prefix(name)?.trim_start().strip_prefix(':')?.trim()))
        };
        let begin = field("Begin time").unwrap_or("");
        let Some(date) = manager::day(begin) else {
            continue;
        };
        // Rows are indented: action, package, reason, repo.
        let rows: Vec<(&str, String, String)> = block
            .lines()
            .filter(|l| l.starts_with("  "))
            .filter_map(|l| {
                let mut words = l.split_whitespace();
                let action = words.next()?;
                let (name, version) = split_nevra(words.next()?)?;
                Some((action, name, version))
            })
            .collect();
        for (action, name, version) in &rows {
            match *action {
                "Install" => history.installs.push(Install {
                    date,
                    name: name.clone(),
                }),
                "Upgrade" => history.upgrades.push(Upgrade {
                    date,
                    name: name.clone(),
                    old: rows
                        .iter()
                        .find(|(a, n, _)| *a == "Replaced" && n == name)
                        .map(|(_, _, old)| old.clone())
                        .unwrap_or_default(),
                    new: version.clone(),
                }),
                _ => {}
            }
        }
        if let Some(full) = full_upgrade(field("Description").unwrap_or(""), date, begin) {
            history.last_full = Some(full);
        }
    }
    history
}

/// The day and time of a transaction whose `command` upgraded everything.
fn full_upgrade(command: &str, date: Day, begin: &str) -> Option<(Day, String)> {
    let verbs = ["upgrade", "update", "distro-sync", "dsync"];
    manager::is_full_upgrade(command, &verbs)
        .then(|| Some((date, begin.get(11..16)?.to_string())))?
}

/// Splits "vim-data-2:9.2-3.fc43.noarch" into the name and the version, without the
/// architecture or a zero epoch.
fn split_nevra(text: &str) -> Option<(String, String)> {
    let (rest, _arch) = text.rsplit_once('.')?;
    let (rest, release) = rest.rsplit_once('-')?;
    let (name, version) = rest.rsplit_once('-')?;
    let version = version.strip_prefix("0:").unwrap_or(version);
    Some((name.to_string(), format!("{version}-{release}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_with_repos_and_reasons() {
        let id = "1b9b3749033c4c38bc7aaecce21d9ae2";
        let list = parse_installed(&format!(
            "jq\t1.8.1-3.fc43\t472805\tDependency\tupdates\tJSON tool\n\
             less\t710-2.fc43\t492210\tExternal User\t<unknown>\tPager\n\
             tree\t2.2.1-2.fc43\t114886\tUser\t@commandline\tTree\n\
             bash\t5.3-2.fc43\t1\tWeak Dependency\t{id}\tShell\n\n"
        ));
        assert_eq!(list.len(), 4);
        assert!(!list[0].explicit && list[1].explicit && !list[3].explicit);
        assert_eq!(list[0].repo.as_deref(), Some("updates"));
        assert_eq!((&list[1].repo, &list[2].repo), (&None, &None));
        assert_eq!(list[3].repo.as_deref(), Some("install image"));
    }

    #[test]
    fn updates_with_old_versions() {
        let old = HashMap::from([("vim-data.noarch".to_string(), "2:9.2.1-1".to_string())]);
        let list = parse_check(
            "vim-data.noarch      2:9.2.2-3.fc43 updates\n\
             openldap.x86_64      2.6.16-1.fc43  updates\n\
             Obsoleting packages\n\
             new.x86_64           1-1            updates\n",
            &old,
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "vim-data");
        assert_eq!(list[0].old.as_deref(), Some("2:9.2.1-1"));
        assert_eq!(list[1].old, None);
    }

    #[test]
    fn a_skipped_repo_is_a_failure() {
        let good = "Updating and loading repositories:\n \
             Fedora 43 - x86_64      100% |  29.2 KiB/s |  22.2 KiB |  00m01s\n";
        assert_eq!(skipped(good), None);
        // One mirror failed, but the next worked.
        let retried = format!("{good}>>> Curl error (28): Timeout\nRepositories loaded.\n");
        assert_eq!(skipped(&retried), None);
        let dead = format!(
            "{good} My repo                 ???% |   0.0   B/s |   0.0   B |  00m00s\n\
             >>> Curl error (7): Could not connect\nRepositories loaded.\n"
        );
        assert_eq!(
            skipped(&dead).unwrap(),
            "couldn't reach the repo \"My repo\""
        );
        let older = "Error: x\nIgnoring repositories: copr, other\n";
        assert_eq!(skipped(older).unwrap(), "couldn't reach copr, other");
    }

    #[test]
    fn history_pairs_new_and_old_versions() {
        let h = parse_history(
            "Transaction ID : 7\nBegin time     : 2026-12-24 12:48:36\nStatus         : Ok\n\
             Description    : dnf -y upgrade\nPackages altered:\n\
             \x20 Action   Package                      Reason Repository\n\
             \x20 Upgrade  tzdata-0:2026f-1.fc43.noarch User   updates\n\
             \x20 Replaced tzdata-0:2026e-1.fc43.noarch User   @System\n\n\
             Transaction ID : 6\nBegin time     : 2026-12-23 10:00:00\n\
             Description    : dnf upgrade jq\nPackages altered:\n\
             \x20 Action        Package                  Reason     Repository\n\
             \x20 Install       jq-0:1.8.1-3.fc43.x86_64 User       updates\n\
             \x20 Reason Change oniguruma-0:6.9-3.x86_64 Dependency @System\n",
        );
        assert_eq!(h.installs.len(), 1);
        assert_eq!(h.installs[0].name, "jq");
        assert_eq!(h.upgrades.len(), 1);
        assert_eq!(h.upgrades[0].old, "2026e-1.fc43");
        assert_eq!(h.upgrades[0].new, "2026f-1.fc43");
        assert_eq!(h.last_full, Some(((2026, 12, 24), "12:48".into())));
        assert_eq!(
            split_nevra("vim-data-2:9.2-3.fc43.noarch"),
            Some(("vim-data".into(), "2:9.2-3.fc43".into()))
        );
    }
}
