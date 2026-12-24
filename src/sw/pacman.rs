//! Installed pacman packages.
//!
//! Each installed package has a folder in pacman's local database
//! (`/var/lib/pacman/local/<name>-<version>/`) whose `desc` file holds its name, version,
//! description, installed size and why it was installed (`%REASON%` 1 = as a dependency;
//! no reason = explicitly). Reading those files directly is much faster than `pacman -Qi`
//! and needs no root.
//!
//! Which repo a package came from: `pacman -Sl` lists every package in the synced repos,
//! so a package found there belongs to that repo, and one found in no repo is *foreign*
//! (from the AUR, or built locally), exactly what `pacman -Qm` reports. Newer pacman also
//! records `%INSTALLED_DB%` in `desc`, used when `pacman -Sl` can't run.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

/// One installed package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// The package name, e.g. "firefox".
    pub name: String,
    /// The installed version, e.g. "146.0-1".
    pub version: String,
    /// The one-line description.
    pub description: String,
    /// Installed size in bytes.
    pub size: u64,
    /// Installed on purpose (`true`) or pulled in as a dependency.
    pub explicit: bool,
    /// The repo it comes from ("core", "extra", ...), or `None` for a foreign package.
    pub repo: Option<String>,
}

/// Every installed package in name order, or `None` when this isn't a pacman system.
pub fn installed() -> Option<Vec<Package>> {
    let db = db_path()?;
    let local = db.join("local");
    let repos = sync_repos();
    let mut packages: Vec<Package> = std::fs::read_dir(&local)
        .ok()?
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("desc")).ok())
        .filter_map(|text| parse_desc(&text))
        .map(|mut p| {
            // The sync repos say where a package comes from today; without them, fall back
            // to the repo recorded at install time.
            if let Some(repos) = &repos {
                p.repo = repos.get(&p.name).cloned();
            }
            p
        })
        .collect();
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Some(packages)
}

/// pacman's database folder: `DBPath` from `pacman-conf`, else the usual place. `None`
/// when there is no local database at all.
fn db_path() -> Option<PathBuf> {
    let configured = Command::new("pacman-conf")
        .arg("DBPath")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let path = configured.unwrap_or_else(|| PathBuf::from("/var/lib/pacman"));
    path.join("local").is_dir().then_some(path)
}

/// The repo of every package in the synced repos, from `pacman -Sl` ("repo name version
/// [installed]" per line). `None` when pacman can't run. When a name is in two repos, the
/// first one listed wins, as it does for pacman itself.
fn sync_repos() -> Option<HashMap<String, String>> {
    let out = Command::new("pacman").arg("-Sl").output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_sync_list(&String::from_utf8_lossy(&out.stdout)))
}

/// Parses `pacman -Sl` output into name → repo.
fn parse_sync_list(text: &str) -> HashMap<String, String> {
    let mut repos = HashMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if let (Some(repo), Some(name)) = (words.next(), words.next()) {
            repos
                .entry(name.to_string())
                .or_insert_with(|| repo.to_string());
        }
    }
    repos
}

/// Parses a local database `desc` file: `%FIELD%` lines, each followed by its value lines
/// and a blank line. `None` when it has no name or version.
fn parse_desc(text: &str) -> Option<Package> {
    let mut fields: HashMap<&str, &str> = HashMap::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if let Some(key) = line.strip_prefix('%').and_then(|l| l.strip_suffix('%')) {
            // Only the first value line matters for the fields read here.
            fields.insert(key, lines.next().unwrap_or("").trim());
        }
    }
    let text = |key: &str| fields.get(key).map(|v| v.to_string());
    Some(Package {
        name: text("NAME").filter(|n| !n.is_empty())?,
        version: text("VERSION")?,
        description: text("DESC").unwrap_or_default(),
        size: fields.get("SIZE").and_then(|s| s.parse().ok()).unwrap_or(0),
        explicit: fields.get("REASON").is_none_or(|r| *r != "1"),
        repo: text("INSTALLED_DB").filter(|r| !r.is_empty()),
    })
}

/// How many packages each repo has, most first (ties by name). Foreign packages are left
/// out.
pub fn repo_counts(packages: &[Package]) -> Vec<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for p in packages {
        if let Some(repo) = &p.repo {
            *counts.entry(repo).or_default() += 1;
        }
    }
    let mut list: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(repo, n)| (repo.to_string(), n))
        .collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

/// One "installed" entry from pacman's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// The day it happened, as (year, month, day) in the log's local time.
    pub date: (i32, u32, u32),
    /// The package name.
    pub name: String,
}

/// Every package installation in pacman's log, oldest first. Upgrades and removals are
/// left out; a package installed twice appears twice. `None` when there's no log.
///
/// The log (`LogFile` from `pacman-conf`, usually `/var/log/pacman.log`) is readable by
/// everyone and is a few megabytes at most; it runs in the background task.
pub fn installs() -> Option<Vec<Install>> {
    Some(parse_log(&read_log()?))
}

/// pacman's log as text: `LogFile` from `pacman-conf`, else `/var/log/pacman.log`. `None`
/// when there's no log (not a pacman system).
pub fn read_log() -> Option<String> {
    let path = Command::new("pacman-conf")
        .arg("LogFile")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/var/log/pacman.log".into());
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The (year, month, day) at the start of a log line ("[2026-07-18T..." or "[2019-01-02 ...").
fn line_date(line: &str) -> Option<(i32, u32, u32)> {
    let date = line.get(1..11)?;
    let mut parts = date.split('-').map(|p| p.parse::<u32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some((i32::try_from(year).ok()?, month, day))
}

/// One package upgrade from pacman's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgrade {
    /// The day it happened, as (year, month, day).
    pub date: (i32, u32, u32),
    /// The package name.
    pub name: String,
    /// The version before.
    pub old: String,
    /// The version after.
    pub new: String,
}

/// Every upgrade in the log, oldest first, from lines like
/// `[2026-12-23T14:40:14-0500] [ALPM] upgraded vim (9.1-1 -> 9.1-2)`.
pub fn upgrades(log: &str) -> Vec<Upgrade> {
    log.lines()
        .filter_map(|line| {
            let rest = line.split_once("] [ALPM] upgraded ")?.1;
            let (name, versions) = rest.split_once(" (")?;
            let (old, new) = versions.trim_end_matches(')').split_once(" -> ")?;
            Some(Upgrade {
                date: line_date(line)?,
                name: name.to_string(),
                old: old.to_string(),
                new: new.to_string(),
            })
        })
        .collect()
}

/// When the last full system upgrade (`pacman -Syu`, or an AUR helper doing one) started:
/// the date and the "HH:MM" time from its log line.
pub fn last_full_upgrade(log: &str) -> Option<((i32, u32, u32), String)> {
    let line = log
        .lines()
        .rev()
        .find(|l| l.contains("] [PACMAN] starting full system upgrade"))?;
    Some((line_date(line)?, line.get(12..17)?.to_string()))
}

/// Parses log lines like `[2026-07-18T19:27:48-0400] [ALPM] installed vim (9.1-1)`. Older
/// pacman wrote `[2019-01-01 12:00]`; only the date at the start is read, so both work.
fn parse_log(text: &str) -> Vec<Install> {
    text.lines()
        .filter_map(|line| {
            let rest = line.split_once("] [ALPM] installed ")?.1;
            let name = rest.split_whitespace().next()?.to_string();
            Some(Install {
                date: line_date(line)?,
                name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = "%NAME%\nlibfoo\n\n%VERSION%\n1.2-3\n\n%DESC%\nA test library\n\n\
%INSTALLED_DB%\nextra\n\n%SIZE%\n2048\n\n%REASON%\n1\n\n%DEPENDS%\nglibc\nzlib\n";

    #[test]
    fn desc_fields_are_read() {
        let p = parse_desc(DESC).unwrap();
        assert_eq!(p.name, "libfoo");
        assert_eq!(p.version, "1.2-3");
        assert_eq!(p.description, "A test library");
        assert_eq!(p.size, 2048);
        assert!(!p.explicit);
        assert_eq!(p.repo.as_deref(), Some("extra"));
    }

    #[test]
    fn no_reason_means_explicit_and_no_name_is_skipped() {
        let p = parse_desc("%NAME%\nvim\n\n%VERSION%\n9.1-1\n").unwrap();
        assert!(p.explicit);
        assert_eq!(p.repo, None);
        assert_eq!(p.size, 0);
        assert!(parse_desc("%VERSION%\n1\n").is_none());
    }

    #[test]
    fn sync_list_keeps_the_first_repo() {
        let repos = parse_sync_list(
            "cachyos-extra vim 9.1-2 [installed]\nextra vim 9.1-1\ncore glibc 2.40-1\n",
        );
        assert_eq!(repos["vim"], "cachyos-extra");
        assert_eq!(repos["glibc"], "core");
    }

    #[test]
    fn repo_counts_skip_foreign_and_sort_by_size() {
        let pkg = |name: &str, repo: Option<&str>| Package {
            name: name.into(),
            version: "1".into(),
            description: String::new(),
            size: 0,
            explicit: true,
            repo: repo.map(String::from),
        };
        let list = [
            pkg("a", Some("extra")),
            pkg("b", Some("core")),
            pkg("c", Some("extra")),
            pkg("d", None),
        ];
        assert_eq!(
            repo_counts(&list),
            vec![("extra".to_string(), 2), ("core".to_string(), 1)]
        );
    }

    #[test]
    fn log_installs_old_and_new_formats() {
        let log = "[2026-07-18T19:27:48-0400] [ALPM] installed iana-etc (20260530-1)\n\
[2026-07-19T10:00:00-0400] [ALPM] upgraded vim (9.1-1 -> 9.1-2)\n\
[2026-07-19T10:00:01-0400] [PACMAN] Running 'pacman -S foo'\n\
[2019-01-02 12:00] [ALPM] installed foo (1.0-1)\n";
        let list = parse_log(log);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "iana-etc");
        assert_eq!(list[0].date, (2026, 7, 18));
        assert_eq!(list[1].date, (2019, 1, 2));
    }

    #[test]
    fn upgrades_and_the_last_full_upgrade() {
        let log = "[2026-12-21T09:00:00-0500] [PACMAN] starting full system upgrade\n\
[2026-12-21T09:00:05-0500] [ALPM] upgraded vim (9.1-1 -> 9.1-2)\n\
[2026-12-23T14:40:09-0500] [PACMAN] starting full system upgrade\n\
[2026-12-23T14:40:14-0500] [ALPM] upgraded lib32-glib2 (2.90.2-1 -> 2.90.3-1)\n";
        let list = upgrades(log);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "vim");
        assert_eq!(list[0].old, "9.1-1");
        assert_eq!(list[1].new, "2.90.3-1");
        assert_eq!(list[1].date, (2026, 12, 23));
        assert_eq!(
            last_full_upgrade(log),
            Some(((2026, 12, 23), "14:40".to_string()))
        );
        assert_eq!(last_full_upgrade("nothing"), None);
    }

    #[test]
    fn this_machine_never_panics() {
        if let Some(list) = installed() {
            assert!(list.windows(2).all(|w| w[0].name <= w[1].name));
        }
    }
}
