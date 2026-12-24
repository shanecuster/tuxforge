//! What dnf and zypper systems share: the rpm database, which is readable without root.

use std::path::Path;
use std::time::SystemTime;

use chrono::{DateTime, Datelike, Local};

use super::manager::{self, Day, History, Install, Package};
use crate::updates::run;

/// The fields asked of `rpm -qa`, separated by tabs: name, version, size, install time,
/// architecture and description.
const FORMAT: &str = "%{NAME}\t%{EVR}\t%{SIZE}\t%{INSTALLTIME}\t%{ARCH}\t%{SUMMARY}\n";

/// One package in the rpm database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The package, not yet knowing its repo or why it was installed.
    pub package: Package,
    /// Its architecture, e.g. "x86_64".
    pub arch: String,
    /// When this version was installed, in seconds since 1970.
    pub installed: i64,
}

/// Every package in the rpm database, or `None` when rpm can't be run.
pub fn all() -> Option<Vec<Record>> {
    let (code, out, _) = run("rpm", &["-qa", "--qf", FORMAT])?;
    (code == Some(0)).then(|| parse(&out))
}

/// Parses `rpm -qa` in [`FORMAT`]. "gpg-pubkey" entries are signing keys, not packages.
fn parse(text: &str) -> Vec<Record> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.splitn(6, '\t');
            let name = f.next().filter(|n| !n.is_empty() && *n != "gpg-pubkey")?;
            let version = f.next()?;
            let size = f.next()?.parse().unwrap_or(0);
            let installed = f.next()?.parse().unwrap_or(0);
            let arch = f.next()?.to_string();
            Some(Record {
                package: Package {
                    name: name.to_string(),
                    version: version.to_string(),
                    description: f.next().unwrap_or("").to_string(),
                    size,
                    explicit: true,
                    repo: None,
                },
                arch,
                installed,
            })
        })
        .collect()
}

/// The day each package last changed. It stands in for a log where there isn't one to read,
/// and can't tell an install from an upgrade ([`History::mixed`]).
pub fn history() -> Option<History> {
    Some(from_records(all()?))
}

/// Records as a history, oldest first.
fn from_records(mut records: Vec<Record>) -> History {
    records.sort_by_key(|r| r.installed);
    History {
        installs: records
            .into_iter()
            .filter_map(|r| {
                Some(Install {
                    date: local_day(r.installed)?,
                    name: r.package.name,
                })
            })
            .collect(),
        mixed: true,
        ..History::default()
    }
}

/// The local day of a time in seconds since 1970.
fn local_day(secs: i64) -> Option<Day> {
    let t = DateTime::from_timestamp(secs, 0)?.with_timezone(&Local);
    Some((t.year(), t.month(), t.day()))
}

/// When the rpm database last changed. Which file that is depends on the distro.
pub fn changed() -> Option<SystemTime> {
    let mut times = Vec::new();
    for dir in ["/usr/lib/sysimage/rpm", "/var/lib/rpm"] {
        for file in ["rpmdb.sqlite", "rpmdb.sqlite-wal", "Packages.db"] {
            times.extend(manager::modified(&Path::new(dir).join(file)));
        }
    }
    times.into_iter().max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_the_days_they_changed() {
        let list = parse(
            "vim\t2:9.2-1\t2048\t1793519260\tx86_64\tThe editor\n\
             gpg-pubkey\t29b7-6a17\t0\t1782141924\t(none)\tA signing key\n\
             bash\t5.3-1\t10\t1782141924\tx86_64\tThe shell\n",
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].package.version, "2:9.2-1");
        assert_eq!(list[0].package.size, 2048);
        assert_eq!(list[0].package.description, "The editor");
        let h = from_records(list);
        assert!(h.mixed && h.upgrades.is_empty());
        assert_eq!(h.installs[0].name, "bash");
        assert_eq!(h.installs[0].date.0, 2026);
    }
}
