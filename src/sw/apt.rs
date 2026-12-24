//! Debian, Ubuntu and other apt systems.
//!
//! - **Packages:** dpkg's status file (`/var/lib/dpkg/status`) has names, versions, sizes and
//!   descriptions. `apt list` adds the suite each comes from ("stable", "noble-updates"),
//!   and apt's `extended_states` says which were pulled in as dependencies.
//! - **Updates:** see [`check`].
//! - **History:** `/var/log/dpkg.log` and its rotated copies, which reach back about a year.
//!   Full upgrades come from `/var/log/apt/history.log`.
//!
//! All of these are readable without root.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};

use super::manager::{self, Day, History, Install, Package, Upgrade};
use crate::updates::{Outcome, Update, reason, run};

/// dpkg's list of packages.
pub const STATUS: &str = "/var/lib/dpkg/status";

/// Every installed package.
pub fn installed() -> Option<Vec<Package>> {
    let status = std::fs::read(STATUS).ok()?;
    let auto = std::fs::read_to_string("/var/lib/apt/extended_states").unwrap_or_default();
    // `-a` lists every version on offer: one that has been superseded is no longer in any
    // suite itself, but the version replacing it is.
    let listed = run("apt", &["list", "--installed", "-a"])
        .map(|(_, out, _)| parse_suites(&out))
        .unwrap_or_default();
    Some(parse_status(
        &String::from_utf8_lossy(&status),
        &parse_auto(&auto),
        &listed,
    ))
}

/// A file of "Key: value" paragraphs separated by blank lines, as one map each. Indented
/// continuation lines are left out.
fn paragraphs(text: &str) -> impl Iterator<Item = HashMap<&str, &str>> {
    text.split("\n\n").map(|p| {
        p.lines()
            .filter(|l| !l.starts_with([' ', '\t']))
            .filter_map(|l| l.split_once(':'))
            .map(|(key, value)| (key, value.trim()))
            .collect()
    })
}

/// "name:arch" for every package apt installed as a dependency.
fn parse_auto(text: &str) -> HashSet<String> {
    paragraphs(text)
        .filter(|p| p.get("Auto-Installed") == Some(&"1"))
        .filter_map(|p| Some(format!("{}:{}", p.get("Package")?, p.get("Architecture")?)))
        .collect()
}

/// The suite of each package in `apt list` output: "vim/stable,now 2:9.1 amd64 [installed]".
/// "now" only means installed, so a package with no other suite is in no repo.
fn parse_suites(text: &str) -> HashMap<String, String> {
    let mut suites = HashMap::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once('/') else {
            continue;
        };
        let first = rest.split_whitespace().next().unwrap_or("");
        if let Some(suite) = first.split(',').find(|s| !s.is_empty() && *s != "now") {
            suites
                .entry(name.to_string())
                .or_insert_with(|| suite.to_string());
        }
    }
    suites
}

/// Parses dpkg's status file. Removed packages whose config files remain are skipped.
fn parse_status(
    text: &str,
    auto: &HashSet<String>,
    suites: &HashMap<String, String>,
) -> Vec<Package> {
    let native = paragraphs(text)
        .find(|p| p.get("Package") == Some(&"dpkg"))
        .and_then(|p| p.get("Architecture").copied());
    paragraphs(text)
        .filter(|p| p.get("Status").is_some_and(|s| s.ends_with(" installed")))
        .filter_map(|p| {
            let name = *p.get("Package")?;
            let arch = p.get("Architecture").copied().unwrap_or("all");
            // extended_states records "all" packages under the machine's own architecture.
            let own = if arch == "all" {
                native.unwrap_or(arch)
            } else {
                arch
            };
            Some(Package {
                // A second architecture's package is written as dpkg does: "libc6:i386".
                name: if native.is_some_and(|n| n != own) {
                    format!("{name}:{arch}")
                } else {
                    name.to_string()
                },
                version: p.get("Version")?.to_string(),
                description: p.get("Description").unwrap_or(&"").to_string(),
                // In KiB.
                size: p
                    .get("Installed-Size")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024,
                explicit: !auto.contains(&format!("{name}:{own}"))
                    && !auto.contains(&format!("{name}:{arch}")),
                repo: suites.get(name).cloned(),
            })
        })
        .collect()
}

/// Packages a simulated `apt-get autoremove` would remove.
pub fn orphans() -> Option<Vec<String>> {
    let (code, out, _) = run("apt-get", &["-s", "autoremove"])?;
    (code == Some(0)).then(|| {
        out.lines()
            .filter_map(|l| l.strip_prefix("Remv ")?.split_whitespace().next())
            .map(String::from)
            .collect()
    })
}

/// Settings for the update check's own copy of the package lists in `dir`.
///
/// Unlike the system's lists, these can be refreshed without root. apt is told to treat any
/// failed download as an error (it normally exits 0 even when offline), to run no hooks, and
/// to skip the extra indexes that software centres use, which are large.
fn config(dir: &str) -> String {
    format!(
        "#clear APT::Update::Pre-Invoke;\n\
         #clear APT::Update::Post-Invoke;\n\
         #clear APT::Update::Post-Invoke-Success;\n\
         #clear Acquire::IndexTargets::deb::DEP-11;\n\
         #clear Acquire::IndexTargets::deb::DEP-11-icons-small;\n\
         #clear Acquire::IndexTargets::deb::DEP-11-icons;\n\
         #clear Acquire::IndexTargets::deb::DEP-11-icons-large;\n\
         #clear Acquire::IndexTargets::deb::DEP-11-icons-hidpi;\n\
         #clear Acquire::IndexTargets::deb::DEP-11-icons-large-hidpi;\n\
         #clear Acquire::IndexTargets::deb::Contents-deb;\n\
         #clear Acquire::IndexTargets::deb::CNF;\n\
         Acquire::Languages \"none\";\n\
         APT::Update::Error-Mode \"any\";\n\
         Debug::NoLocking \"true\";\n\
         Dir::State::Lists \"{dir}/lists\";\n\
         Dir::Cache \"{dir}/cache\";\n\
         Dir::Cache::pkgcache \"\";\n\
         Dir::Cache::srcpkgcache \"\";\n"
    )
}

/// Refreshes a private copy of the package lists in `~/.cache/tuxforge/apt`, then asks
/// apt-get to simulate a full upgrade from it. Nothing is installed, and the system's own
/// lists aren't touched. Packages apt would hold back (a phased Ubuntu update, say) aren't
/// counted, since an upgrade wouldn't install them either.
pub fn check() -> Outcome {
    let prepared = manager::private_lists("apt").and_then(|dir| {
        std::fs::create_dir_all(dir.join("lists/partial"))?;
        std::fs::create_dir_all(dir.join("cache/archives/partial"))?;
        let file = dir.join("apt.conf");
        std::fs::write(&file, config(&dir.to_string_lossy()))?;
        Ok(file)
    });
    let file = match prepared {
        Ok(file) => file.to_string_lossy().into_owned(),
        Err(e) => return Outcome::Failed(format!("can't write the package lists: {e}")),
    };
    // Refresh, then simulate.
    let Some((code, _, err)) = run("apt-get", &["-c", &file, "-q", "update"]) else {
        return Outcome::Unavailable("needs apt-get".into());
    };
    if code != Some(0) || err.contains("Failed to fetch") {
        return Outcome::Failed(failure(&err, "apt-get update failed"));
    }
    match run("apt-get", &["-c", &file, "-s", "dist-upgrade"]) {
        Some((Some(0), out, _)) => Outcome::Updates(parse_simulation(&out)),
        Some((_, _, err)) => Outcome::Failed(failure(&err, "apt-get couldn't work out updates")),
        None => Outcome::Unavailable("needs apt-get".into()),
    }
}

/// apt's first error. The last one is usually only a summary.
fn failure(err: &str, fallback: &str) -> String {
    let first = err.lines().find(|l| l.starts_with("E: "));
    reason(first.map_or(err, |l| l.trim_start_matches("E: ")), fallback)
}

/// Parses "Inst vim [2:9.1] (2:9.2 Debian:13/stable [amd64])" lines. A line with no old
/// version is a new dependency, not an update.
fn parse_simulation(text: &str) -> Vec<Update> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.strip_prefix("Inst ")?.split_whitespace();
            let name = words.next()?;
            let old = words.next()?.strip_prefix('[')?.strip_suffix(']')?;
            let new = words.next()?.strip_prefix('(')?;
            Some(Update {
                name: name.to_string(),
                old: Some(old.to_string()),
                new: new.to_string(),
            })
        })
        .collect()
}

/// Installs and upgrades from dpkg's log, and the last full upgrade from apt's.
pub fn history() -> Option<History> {
    let logs = rotated(Path::new("/var/log/dpkg.log"));
    if logs.is_empty() {
        return None;
    }
    let mut history = History::default();
    for text in logs.iter().rev() {
        parse_log(text, &mut history);
    }
    history.last_full = rotated(Path::new("/var/log/apt/history.log"))
        .iter()
        .find_map(|text| last_full_upgrade(text));
    Some(history)
}

/// The text of a log and its rotated copies ("x.log.1", "x.log.2.gz"...), newest first. The
/// compressed ones are unpacked by `gzip`, which every distro has.
fn rotated(path: &Path) -> Vec<String> {
    let plain = |p: &str| {
        std::fs::read(p)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    let base = path.to_string_lossy();
    let mut logs: Vec<String> = plain(&base).into_iter().collect();
    for n in 1..=24 {
        let name = format!("{base}.{n}");
        let packed = format!("{name}.gz");
        let text = plain(&name).or_else(|| {
            if !Path::new(&packed).exists() {
                return None;
            }
            let out = Command::new("gzip")
                .args(["-dc", &packed])
                .stdin(Stdio::null())
                .output()
                .ok()?;
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        });
        match text {
            Some(text) => logs.push(text),
            None => break,
        }
    }
    logs
}

/// Adds the installs and upgrades in one dpkg log to `history`, from lines like
/// "2026-12-24 12:45:49 upgrade vim:amd64 2:9.1 2:9.2".
fn parse_log(text: &str, history: &mut History) {
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [date, _, action, package, old, new] = words[..] else {
            continue;
        };
        let Some(date) = manager::day(date) else {
            continue;
        };
        let name = package.split(':').next().unwrap_or(package).to_string();
        match action {
            "install" => history.installs.push(Install { date, name }),
            // The same version again is a reinstall.
            "upgrade" if old != new => history.upgrades.push(Upgrade {
                date,
                name,
                old: old.to_string(),
                new: new.to_string(),
            }),
            _ => {}
        }
    }
}

/// The last full upgrade in one of apt's history logs, whose paragraphs have a
/// "Start-Date: 2026-12-24  12:45:49" and a "Commandline: apt full-upgrade".
fn last_full_upgrade(text: &str) -> Option<(Day, String)> {
    let verbs = ["upgrade", "full-upgrade", "dist-upgrade", "safe-upgrade"];
    let entry = paragraphs(text)
        .filter(|p| {
            p.get("Commandline")
                .is_some_and(|c| manager::is_full_upgrade(c, &verbs))
        })
        .last()?;
    let mut start = entry.get("Start-Date")?.split_whitespace();
    let day = manager::day(start.next()?)?;
    Some((day, start.next()?.get(..5)?.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_with_suites_and_reasons() {
        let status = "Package: dpkg\nStatus: install ok installed\nArchitecture: amd64\nVersion: 1.22\n\n\
            Package: libc6\nStatus: install ok installed\nInstalled-Size: 100\nArchitecture: amd64\n\
            Version: 2.41-12\nDescription: GNU C Library\n More text: here\n\n\
            Package: libc6\nStatus: install ok installed\nArchitecture: i386\nVersion: 2.41-12\n\n\
            Package: gone\nStatus: deinstall ok config-files\nArchitecture: amd64\nVersion: 1\n\n\
            Package: handmade\nStatus: install ok installed\nArchitecture: all\nVersion: 1.0\n";
        let auto = parse_auto(
            "Package: libc6\nArchitecture: amd64\nAuto-Installed: 1\n\n\
             Package: handmade\nArchitecture: amd64\nAuto-Installed: 0\n",
        );
        // libc6's installed version is in no suite any more, but a newer one is.
        let suites = parse_suites(
            "Listing...\nlibc6/stable-security 2.41-13 amd64 [upgradable from: 2.41-12]\n\
             libc6/now 2.41-12 amd64 [installed,upgradable to: 2.41-13]\n\n\
             handmade/now 1.0 all [installed,local]\n\ndpkg/stable,now 1.22 amd64 [installed]\n",
        );
        let list = parse_status(status, &auto, &suites);
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["dpkg", "libc6", "libc6:i386", "handmade"]);
        assert_eq!(list[1].size, 100 * 1024);
        assert_eq!(list[1].description, "GNU C Library");
        assert_eq!(list[1].repo.as_deref(), Some("stable-security"));
        assert!(!list[1].explicit && list[0].explicit && list[3].explicit);
        assert_eq!(list[3].repo, None);
    }

    #[test]
    fn a_simulated_upgrade_lists_updates_only() {
        let list = parse_simulation(
            "Reading package lists...\n\
             Inst libc6 [2.41-12+deb13u5] (2.41-12+deb13u6 Debian-Security:13/stable-security [amd64])\n\
             Inst new-dep (1.0 Debian:13/stable [amd64])\n\
             Conf libc6 (2.41-12+deb13u6 Debian-Security:13/stable-security [amd64])\n",
        );
        assert_eq!(
            list,
            [Update {
                name: "libc6".into(),
                old: Some("2.41-12+deb13u5".into()),
                new: "2.41-12+deb13u6".into(),
            }]
        );
    }

    #[test]
    fn the_first_error_is_the_reason() {
        let err = "E: Failed to fetch http://x/InRelease  Unable to connect\n\
                   E: Some index files failed to download. They have been ignored.\n";
        assert_eq!(
            failure(err, "x"),
            "Failed to fetch http://x/InRelease  Unable to connect"
        );
        assert_eq!(failure("", "fallback"), "fallback");
    }

    #[test]
    fn logs_give_installs_upgrades_and_the_last_full_upgrade() {
        let mut h = History::default();
        parse_log(
            "2026-12-24 12:45:49 startup archives unpack\n\
             2026-12-24 12:45:49 install procps:amd64 <none> 2:4.0.4-9\n\
             2026-12-24 12:45:49 status installed procps:amd64 2:4.0.4-9\n\
             2026-12-25 09:00:00 upgrade vim:amd64 9.1 9.2\n\
             2026-12-25 09:00:00 upgrade same:amd64 1 1\n",
            &mut h,
        );
        assert_eq!(h.installs.len(), 1);
        assert_eq!(h.installs[0].name, "procps");
        assert_eq!(h.upgrades.len(), 1);
        assert_eq!(h.upgrades[0].date, (2026, 12, 25));
        assert_eq!(h.upgrades[0].new, "9.2");
        let log = "\nStart-Date: 2026-12-01  08:30:00\nCommandline: apt full-upgrade\nEnd-Date: x\n\n\
                   Start-Date: 2026-12-02  09:00:00\nCommandline: apt install vim\nEnd-Date: x\n";
        assert_eq!(
            last_full_upgrade(log),
            Some(((2026, 12, 1), "08:30".into()))
        );
        assert_eq!(last_full_upgrade(""), None);
    }
}
