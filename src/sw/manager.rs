//! The package manager behind the Software, Updates and Insights views.
//!
//! [`Manager`] is the one interface the views use. Each method hands over to the module
//! for the system's own tool, so a view never needs to know which one it is:
//!
//! | Manager | Module | Packages from | Updates from |
//! | ------- | ------ | ------------- | ------------ |
//! | pacman  | [`super::pacman`] | pacman's local database | `checkupdates` |
//! | apt     | [`super::apt`]    | dpkg's status file | a simulated `dist-upgrade` |
//! | dnf     | [`super::dnf`]    | `dnf repoquery --installed` | `dnf check-upgrade` |
//! | zypper  | [`super::zypper`] | `rpm -qa` and `zypper packages` | `zypper list-updates` |
//!
//! **Report only.** Every command here reads, or simulates. None needs root, and any package
//! lists they download go into the user's own cache, never the system's.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

use super::{apt, dnf, pacman, zypper};
use crate::insights::Orphan;
use crate::os::OsRelease;
use crate::updates::Outcome;

/// A calendar day: (year, month, day), in local time.
pub type Day = (i32, u32, u32);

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
    /// The repo it comes from ("core", "stable", "updates"...), or `None` for a foreign
    /// package: one no repo has.
    pub repo: Option<String>,
}

/// One package installation, from the manager's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    /// The day it happened.
    pub date: Day,
    /// The package name.
    pub name: String,
}

/// One package upgrade, from the manager's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgrade {
    /// The day it happened.
    pub date: Day,
    /// The package name.
    pub name: String,
    /// The version before.
    pub old: String,
    /// The version after.
    pub new: String,
}

/// What the manager's log says has been installed and upgraded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// Every installation, oldest first.
    pub installs: Vec<Install>,
    /// Every upgrade, oldest first. Empty when `mixed`.
    pub upgrades: Vec<Upgrade>,
    /// When the last full system upgrade started: the day and "HH:MM".
    pub last_full: Option<(Day, String)>,
    /// There is no readable log, so `installs` holds the day each package last changed,
    /// whether that was an install or an upgrade.
    pub mixed: bool,
}

/// The files a manager leaves beside a config it didn't want to overwrite, and how to
/// describe them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leftovers {
    /// The card's title.
    pub title: &'static str,
    /// Endings of a new default version, left beside yours. The first is the usual one.
    pub new: &'static [&'static str],
    /// Endings of your old version, kept when it was replaced or its package removed.
    pub old: &'static [&'static str],
    /// How to deal with them.
    pub hint: &'static str,
}

/// A supported package manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// Arch, CachyOS and other pacman systems.
    Pacman,
    /// Debian, Ubuntu and their relatives.
    Apt,
    /// Fedora and its relatives.
    Dnf,
    /// openSUSE and SUSE.
    Zypper,
}

impl Manager {
    /// Every manager, in the order they are looked for.
    pub const ALL: [Manager; 4] = [Manager::Pacman, Manager::Apt, Manager::Dnf, Manager::Zypper];

    /// This system's manager, or `None` when it has none of these. Looked up once: it can't
    /// change while tuxforge runs.
    pub fn current() -> Option<Manager> {
        static CURRENT: OnceLock<Option<Manager>> = OnceLock::new();
        *CURRENT.get_or_init(|| Manager::pick(&OsRelease::load(), Manager::in_use))
    }

    /// The manager the distro is known to use, if it is really there; otherwise the first
    /// one that is. The distro goes first because a system can have another one's tools
    /// installed (dpkg on Arch, to build Debian packages, say).
    fn pick(os: &OsRelease, in_use: impl Fn(Manager) -> bool) -> Option<Manager> {
        std::iter::once(&os.id)
            .chain(&os.id_like)
            .filter_map(|id| match id.as_str() {
                "arch" | "cachyos" => Some(Manager::Pacman),
                "debian" | "ubuntu" => Some(Manager::Apt),
                "fedora" | "rhel" | "centos" => Some(Manager::Dnf),
                "suse" | "opensuse" => Some(Manager::Zypper),
                _ => None,
            })
            .chain(Manager::ALL)
            .find(|m| in_use(*m))
    }

    /// Whether this manager has a package database here.
    fn in_use(self) -> bool {
        match self {
            Manager::Pacman => pacman::db_path().is_some(),
            Manager::Apt => {
                on_path("apt-get")
                    && std::fs::metadata(apt::STATUS).is_ok_and(|m| m.is_file() && m.len() > 0)
            }
            Manager::Dnf => on_path("dnf"),
            Manager::Zypper => on_path("zypper"),
        }
    }

    /// The command that installs `package`, for you to run.
    pub fn install_command(self, package: &str) -> String {
        let install = match self {
            Manager::Pacman => "pacman -S",
            Manager::Apt => "apt install",
            Manager::Dnf => "dnf install",
            Manager::Zypper => "zypper install",
        };
        format!("sudo {install} {package}")
    }

    /// Every installed package in name order, or `None` when they can't be read.
    pub fn installed(self) -> Option<Vec<Package>> {
        let mut packages = match self {
            Manager::Pacman => pacman::installed(),
            Manager::Apt => apt::installed(),
            Manager::Dnf => dnf::installed(),
            Manager::Zypper => zypper::installed(),
        }?;
        packages.sort_by(|a, b| a.name.cmp(&b.name));
        Some(packages)
    }

    /// The log's installs and upgrades, or `None` when there is nothing to read.
    pub fn history(self) -> Option<History> {
        match self {
            Manager::Pacman => pacman::history(),
            Manager::Apt => apt::history(),
            // Older dnf writes its history in a form dnf.rs doesn't read.
            Manager::Dnf => dnf::history().or_else(super::rpm::history),
            Manager::Zypper => super::rpm::history(),
        }
    }

    /// What [`Manager::history`] reads, in words.
    pub fn log_name(self) -> &'static str {
        match self {
            Manager::Pacman => "pacman's log",
            Manager::Apt => "dpkg's log",
            Manager::Dnf => "dnf's history",
            Manager::Zypper => "the package database",
        }
    }

    /// Whether upgrades are on record. zypper's log is only readable by root, and doesn't
    /// tell an upgrade from an install.
    pub fn logs_upgrades(self) -> bool {
        self != Manager::Zypper
    }

    /// When packages last changed: a cheap look at one file's date, to notice an upgrade.
    pub fn changed(self) -> Option<SystemTime> {
        match self {
            Manager::Pacman => modified(Path::new("/var/log/pacman.log")),
            Manager::Apt => modified(Path::new(apt::STATUS)),
            Manager::Dnf | Manager::Zypper => super::rpm::changed(),
        }
    }

    /// Packages installed as dependencies that nothing needs any more. `None` when the
    /// manager couldn't say.
    pub fn orphans(self) -> Option<Vec<Orphan>> {
        let names = match self {
            Manager::Pacman => pacman::orphans(),
            Manager::Apt => apt::orphans(),
            Manager::Dnf => dnf::orphans(),
            Manager::Zypper => zypper::orphans(),
        }?;
        if names.is_empty() {
            return Some(Vec::new());
        }
        let packages = self.installed().unwrap_or_default();
        let size = |name: &str| packages.iter().find(|p| p.name == name).map(|p| p.size);
        Some(
            names
                .into_iter()
                .map(|name| Orphan {
                    size: size(&name).unwrap_or(0),
                    name,
                })
                .collect(),
        )
    }

    /// Checks the repos for updates. Slow: it uses the network.
    pub fn check(self) -> Outcome {
        match self {
            Manager::Pacman => pacman::check(),
            Manager::Apt => apt::check(),
            Manager::Dnf => dnf::check(),
            Manager::Zypper => zypper::check(),
        }
    }

    /// The config files this manager leaves behind.
    pub fn leftovers(self) -> Leftovers {
        let rpm = Leftovers {
            title: ".rpmnew files",
            new: &[".rpmnew"],
            old: &[".rpmsave", ".rpmorig"],
            hint: "merge with rpmconf -a",
        };
        match self {
            Manager::Pacman => Leftovers {
                title: ".pacnew files",
                new: &[".pacnew"],
                old: &[".pacsave"],
                hint: "merge with pacdiff",
            },
            Manager::Apt => Leftovers {
                title: ".dpkg-dist files",
                new: &[".dpkg-dist", ".ucf-dist"],
                old: &[".dpkg-old", ".ucf-old"],
                hint: "compare with diff",
            },
            Manager::Dnf => rpm,
            Manager::Zypper => Leftovers {
                hint: "merge by hand",
                ..rpm
            },
        }
    }
}

/// Whether `program` is on `PATH`.
pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()))
}

/// When the file at `path` was last changed.
pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The folder for `tool`'s own copy of the package lists, created if needed. Update checks
/// refresh these instead of the system's lists, which only root can write.
pub fn private_lists(tool: &str) -> std::io::Result<PathBuf> {
    let dir = crate::config::cache_dir().join(tool);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// The day at the start of `text`, written "2026-12-24".
pub fn day(text: &str) -> Option<Day> {
    let mut parts = text.get(..10)?.split('-').map(|p| p.parse::<u32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some((i32::try_from(year).ok()?, month, day))
}

/// Whether `command` upgraded the whole system: one of `verbs` with only options after it,
/// so "apt full-upgrade -y" counts and "dnf upgrade vim" doesn't.
pub fn is_full_upgrade(command: &str, verbs: &[&str]) -> bool {
    let mut words = command
        .split_whitespace()
        .skip(1)
        .filter(|w| !w.starts_with('-'));
    words.next().is_some_and(|w| verbs.contains(&w)) && words.next().is_none()
}

/// How many packages each repo has, most first (ties by name). Foreign packages are left
/// out.
pub fn repo_counts(packages: &[Package]) -> Vec<(String, usize)> {
    let mut counts: std::collections::HashMap<&str, usize> = Default::default();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distro_picks_the_manager() {
        let pick = |text: &str, there: &[Manager]| {
            Manager::pick(&OsRelease::parse(text), |m| there.contains(&m))
        };
        use Manager::*;
        for (text, manager) in [
            ("ID=cachyos\nID_LIKE=arch\n", Pacman),
            ("ID=debian\n", Apt),
            ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", Apt),
            ("ID=fedora\n", Dnf),
            ("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n", Dnf),
            (
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n",
                Zypper,
            ),
        ] {
            // Another manager's tools being there too doesn't matter.
            assert_eq!(pick(text, &Manager::ALL), Some(manager), "{text}");
        }
        // An unknown distro gets whichever is there, and one without its manager gets none.
        assert_eq!(pick("ID=mydistro\n", &[Dnf]), Some(Dnf));
        assert_eq!(pick("ID=debian\n", &[]), None);
    }

    #[test]
    fn full_upgrades_name_no_package() {
        let verbs = ["upgrade", "full-upgrade"];
        assert!(is_full_upgrade("apt full-upgrade -y", &verbs));
        assert!(is_full_upgrade("dnf -y upgrade --refresh", &verbs));
        assert!(!is_full_upgrade("dnf upgrade vim", &verbs));
        assert!(!is_full_upgrade("apt install upgrade", &verbs));
        assert!(!is_full_upgrade("", &verbs));
    }

    #[test]
    fn days_are_read_from_dates() {
        assert_eq!(day("2026-12-24 12:45:49"), Some((2026, 12, 24)));
        assert_eq!(day("yesterday or so"), None);
        assert_eq!(day("2026"), None);
    }
}
