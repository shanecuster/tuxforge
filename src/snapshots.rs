//! Snapper snapshots, for the Insights view.
//!
//! Only root may list snapshots, and tuxforge never runs `sudo`. So, as with the RAM
//! details (see [`crate::hw::memory`]), you save the list to a cache file yourself:
//! ```text
//! sudo snapper -c root list > ~/.cache/tuxforge/snapshots.txt
//! ```
//! The file is only as fresh as the last time you ran that, so its age is read too.
//!
//! Without the file there is still pacman's log: snap-pac prints the number of each
//! snapshot it takes around a transaction. That shows snapshots being made but never
//! deleted, so those may no longer exist.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};

/// The listing half of the command that makes the cache file. The card shows both halves.
pub const LIST_COMMAND: &str = "sudo snapper -c root list";

/// The other half: where the list goes.
pub const REDIRECT: &str = "> ~/.cache/tuxforge/snapshots.txt";

/// The snapper config the command lists.
const CONFIG: &str = "root";

/// Where the cache file lives.
pub fn cache_path() -> PathBuf {
    crate::config::cache_dir().join("snapshots.txt")
}

/// One snapshot, from snapper's list or from pacman's log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Its number.
    pub number: u32,
    /// "single", "pre" or "post".
    pub kind: String,
    /// When it was taken, in seconds since 1970, if the date could be read.
    pub taken: Option<i64>,
    /// The date as written, shown when it couldn't be read.
    pub date: String,
    /// What it was for: snapper's description, or the pacman command.
    pub description: String,
    /// Marked important, so snapper keeps it longer.
    pub important: bool,
}

/// What the cache file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Saved {
    /// There is no file.
    #[default]
    Missing,
    /// There is a file, but not a snapper list. An empty one is left behind when the
    /// command fails, since the shell creates the file first.
    Unreadable,
    /// The list, oldest first, and when the file was written (seconds since 1970).
    List(Vec<Snapshot>, i64),
}

/// How many snapshots snapper keeps, from its config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    /// The most numbered snapshots kept (`NUMBER_LIMIT`; may be a range, "2-10"), when
    /// numbered cleanup is on.
    pub numbered: Option<String>,
    /// The same for important ones.
    pub important: Option<String>,
    /// Whether snapper also takes hourly timeline snapshots.
    pub timeline: bool,
}

/// Everything the card shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshots {
    /// Whether snapper has a root config on this system.
    pub configured: bool,
    /// The list you saved.
    pub saved: Saved,
    /// Whether this system has a pacman log, the only one snapshots are recorded in.
    pub has_log: bool,
    /// Snapshots snap-pac recorded in pacman's log, oldest first.
    pub logged: Vec<Snapshot>,
    /// Snapper's limits; `None` when its config can't be read.
    pub limits: Option<Limits>,
    /// When snapper next deletes snapshots over its limits (seconds since 1970).
    pub next_cleanup: Option<i64>,
    /// Whether the cache folder is missing, so the command needs a `mkdir` first.
    pub no_cache_dir: bool,
}

/// Reads everything. Run it in a background task: pacman's log can be megabytes.
pub fn load() -> Snapshots {
    let config = Path::new("/etc/snapper/configs").join(CONFIG);
    let home = std::env::var("HOME").unwrap_or_default();
    let log = crate::sw::pacman::read_log();
    let mut snapshots = Snapshots {
        configured: set_up(),
        saved: saved(&cache_path()),
        has_log: log.is_some(),
        logged: log.map(|log| parse_log(&log)).unwrap_or_default(),
        limits: std::fs::read_to_string(config)
            .ok()
            .map(|text| parse_limits(&text)),
        next_cleanup: crate::insights::next_run("snapper-cleanup.timer"),
        no_cache_dir: !crate::config::cache_dir().is_dir(),
    };
    let listed = match &mut snapshots.saved {
        Saved::List(list, _) => list.as_mut_slice(),
        _ => &mut [],
    };
    for s in listed.iter_mut().chain(&mut snapshots.logged) {
        s.description = tidy(&s.description, &home);
    }
    snapshots
}

/// A description made fit to show: `~` for the home folder, so no user name shows, and
/// without the `--color always` that AUR helpers add, which would fill a narrow card.
fn tidy(description: &str, home: &str) -> String {
    let text = description.replace("--color always ", "");
    if home.len() > 1 {
        text.replace(home, "~")
    } else {
        text
    }
}

/// Whether there is anything to show: a snapper config for `/`, or a list you saved. A
/// config folder only root may look in counts, since snapper made it.
pub fn set_up() -> bool {
    let config = Path::new("/etc/snapper/configs").join(CONFIG);
    let hidden = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
    cache_path().exists()
        || match config.metadata() {
            Ok(_) => true,
            Err(e) => hidden(&e),
        }
}

/// Reads the cache file at `path`.
fn saved(path: &Path) -> Saved {
    let Ok(meta) = std::fs::metadata(path) else {
        return Saved::Missing;
    };
    let written = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| parse_list(&text))
        .map_or(Saved::Unreadable, |list| Saved::List(list, written))
}

/// Parses `snapper list`: a table with "│" (or "|" in a plain-ASCII locale) between its
/// columns. Columns are found by heading, since versions of snapper differ in which they
/// show. Snapshot 0 is the live system, not a snapshot, so it is left out. `None` when
/// there is no such table.
fn parse_list(text: &str) -> Option<Vec<Snapshot>> {
    let cells = |line: &str| -> Vec<String> {
        line.split(['│', '|'])
            .map(|c| c.trim().to_string())
            .collect()
    };
    let mut lines = text.lines().map(cells);
    let headings = lines.find(|row| row.iter().any(|c| c == "#"))?;
    let column = |name: &str| headings.iter().position(|h| h == name);
    let number = column("#")?;
    let (kind, date) = (column("Type")?, column("Date")?);
    let (description, userdata) = (column("Description"), column("Userdata"));

    let mut list: Vec<Snapshot> = lines
        .filter_map(|row| {
            let cell = |at: Option<usize>| at.and_then(|i| row.get(i)).cloned().unwrap_or_default();
            // A mark after the number ("12*") means mounted or the default.
            let number = cell(Some(number))
                .trim_end_matches(|c: char| !c.is_ascii_digit())
                .parse()
                .ok()
                .filter(|n| *n > 0)?;
            let date = cell(Some(date));
            Some(Snapshot {
                number,
                kind: cell(Some(kind)),
                taken: parse_date(&date),
                date,
                description: cell(description),
                important: cell(userdata).contains("important=yes"),
            })
        })
        .collect();
    list.sort_by_key(|s| s.number);
    Some(list)
}

/// Parses the date forms snapper writes in common locales, as local time.
fn parse_date(text: &str) -> Option<i64> {
    [
        "%a %d %b %Y %I:%M:%S %p %Z", // en_US: Wed 23 Dec 2026 12:49:22 PM EST
        "%a %d %b %Y %H:%M:%S %Z",    // en_GB: Wed 23 Dec 2026 12:49:22 GMT
        "%a %b %e %H:%M:%S %Y",       // C:     Wed Dec 23 12:49:22 2026
        "%Y-%m-%d %H:%M:%S",          // --iso: 2026-12-23 12:49:22
    ]
    .iter()
    .find_map(|form| NaiveDateTime::parse_from_str(text, form).ok())
    .and_then(|t| Local.from_local_datetime(&t).earliest())
    .map(|t| t.timestamp())
}

/// The snapshots snap-pac recorded in pacman's log, oldest first. Around a transaction the
/// log reads:
/// ```text
/// [2026-12-23T21:31:12-0500] [PACMAN] Running 'pacman -S fwupd'
/// [2026-12-23T21:31:15-0500] [ALPM] running '05-snap-pac-pre.hook'...
/// [2026-12-23T21:31:15-0500] [ALPM-SCRIPTLET] ==> root: 1017
/// ...
/// [2026-12-23T21:31:16-0500] [ALPM] running 'zz-snap-pac-post.hook'...
/// [2026-12-23T21:31:16-0500] [ALPM-SCRIPTLET] ==> root: 1018
/// ```
fn parse_log(log: &str) -> Vec<Snapshot> {
    let mut list = Vec::new();
    let mut command = "";
    // Which snap-pac hook is running, if either is.
    let mut hook = None;
    for line in log.lines() {
        if let Some((_, rest)) = line.split_once("] [PACMAN] Running '") {
            command = rest.trim_end_matches('\'');
        } else if let Some((_, rest)) = line.split_once("] [ALPM] running '") {
            hook = if rest.contains("snap-pac-pre") {
                Some("pre")
            } else if rest.contains("snap-pac-post") {
                Some("post")
            } else {
                None
            };
        } else if let Some(kind) = hook
            && let Some((start, rest)) = line.split_once("] [ALPM-SCRIPTLET] ==> ")
            && let Some((CONFIG, number)) = rest.split_once(": ")
            && let Ok(number) = number.trim().parse()
        {
            let date = start.trim_start_matches('[');
            list.push(Snapshot {
                number,
                kind: kind.to_string(),
                taken: DateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S%z")
                    .ok()
                    .map(|t| t.timestamp()),
                date: date.to_string(),
                description: command.to_string(),
                important: false,
            });
            // The post snapshot ends the transaction. The next may have no command line
            // (graphical tools don't log one), so don't reuse this one.
            if kind == "post" {
                command = "";
            }
        }
    }
    list
}

/// Parses snapper's config (`KEY="value"` lines).
fn parse_limits(text: &str) -> Limits {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim_matches('"').to_string())
            .filter(|v| !v.is_empty())
    };
    let on = |key: &str| value(key).as_deref() == Some("yes");
    let numbered = on("NUMBER_CLEANUP");
    Limits {
        numbered: value("NUMBER_LIMIT").filter(|_| numbered),
        important: value("NUMBER_LIMIT_IMPORTANT").filter(|_| numbered),
        timeline: on("TIMELINE_CREATE"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds since 1970 for a local time on Dec 23 2026.
    fn at(hour: u32, minute: u32, second: u32) -> Option<i64> {
        Local
            .with_ymd_and_hms(2026, 12, 23, hour, minute, second)
            .earliest()
            .map(|t| t.timestamp())
    }

    const TABLE: &str = "\
   # │ Type   │ Pre # │ Date                            │ User │ Cleanup │ Description │ Userdata
─────┼────────┼───────┼─────────────────────────────────┼──────┼─────────┼─────────────┼──────────────
  0  │ single │       │                                 │ root │         │ current     │
 12* │ single │       │ Wed 23 Dec 2026 09:00:00 AM EST │ root │         │ by hand     │
1013 │ pre    │       │ Wed 23 Dec 2026 12:49:22 PM EST │ root │ number  │ pacman -Syu │ important=yes
1014 │ post   │  1013 │ some other form                 │ root │ number  │ vim         │
";

    #[test]
    fn the_table_without_the_live_system() {
        let list = parse_list(TABLE).unwrap();
        let numbers: Vec<u32> = list.iter().map(|s| s.number).collect();
        assert_eq!(numbers, [12, 1013, 1014]);
        assert_eq!(list[1].kind, "pre");
        assert_eq!(list[1].taken, at(12, 49, 22));
        assert_eq!(list[1].description, "pacman -Syu");
        assert!(list[1].important && !list[2].important);
        // A date in an unknown form is kept as written.
        assert_eq!(list[2].taken, None);
        assert_eq!(list[2].date, "some other form");
        // The ASCII table reads the same.
        assert_eq!(parse_list(&TABLE.replace('│', "|")), Some(list));
    }

    #[test]
    fn dates_in_common_locales() {
        for text in [
            "Wed 23 Dec 2026 12:49:22 PM EST",
            "Wed 23 Dec 2026 12:49:22 GMT",
            "Wed Dec 23 12:49:22 2026",
            "2026-12-23 12:49:22",
        ] {
            assert_eq!(parse_date(text), at(12, 49, 22), "{text}");
        }
    }

    #[test]
    fn missing_empty_and_good_files() {
        let path = std::env::temp_dir().join(format!("tuxforge-snap-{}", std::process::id()));
        assert_eq!(saved(&path), Saved::Missing);
        // What a failed `sudo` leaves behind.
        std::fs::write(&path, "").unwrap();
        assert_eq!(saved(&path), Saved::Unreadable);
        std::fs::write(&path, TABLE).unwrap();
        let good = saved(&path);
        std::fs::remove_file(&path).unwrap();
        let Saved::List(list, written) = good else {
            panic!("{good:?}");
        };
        assert_eq!(list.len(), 3);
        assert!((Local::now().timestamp() - written).abs() < 60);
    }

    #[test]
    fn snapshots_in_the_pacman_log() {
        let log = "\
[2026-12-23T21:31:12-0500] [PACMAN] Running 'pacman -S fwupd'
[2026-12-23T21:31:15-0500] [ALPM] running '05-snap-pac-pre.hook'...
[2026-12-23T21:31:15-0500] [ALPM-SCRIPTLET] ==> root: 1017
[2026-12-23T21:31:15-0500] [ALPM-SCRIPTLET] ==> home: 7
[2026-12-23T21:31:15-0500] [ALPM] running '90-mkinitcpio-install.hook'...
[2026-12-23T21:31:15-0500] [ALPM-SCRIPTLET] ==> root: 99
[2026-12-23T21:31:16-0500] [ALPM] running 'zz-snap-pac-post.hook'...
[2026-12-23T21:31:16-0500] [ALPM-SCRIPTLET] ==> root: 1018
[2026-12-24T08:00:00-0500] [ALPM] running '05-snap-pac-pre.hook'...
[2026-12-24T08:00:00-0500] [ALPM-SCRIPTLET] ==> root: 1019
";
        let list = parse_log(log);
        let found: Vec<(u32, &str, &str)> = list
            .iter()
            .map(|s| (s.number, s.kind.as_str(), s.description.as_str()))
            .collect();
        // Other configs and other hooks' output are ignored, and a transaction without a
        // command line doesn't borrow the last one's.
        assert_eq!(
            found,
            [
                (1017, "pre", "pacman -S fwupd"),
                (1018, "post", "pacman -S fwupd"),
                (1019, "pre", ""),
            ]
        );
        assert_eq!(list[1].taken.unwrap() - list[0].taken.unwrap(), 1);
    }

    #[test]
    fn descriptions_lose_the_home_folder_and_colour_flag() {
        assert_eq!(
            tidy("pacman --color always -U /home/me/x.zst", "/home/me"),
            "pacman -U ~/x.zst"
        );
        assert_eq!(tidy("pacman -Syu", ""), "pacman -Syu");
    }

    #[test]
    fn limits_from_the_config() {
        let text = "# x\nNUMBER_CLEANUP=\"yes\"\nNUMBER_LIMIT=\"50\"\n\
                    NUMBER_LIMIT_IMPORTANT=\"15\"\nTIMELINE_CREATE=\"no\"\n";
        let limits = parse_limits(text);
        assert_eq!(limits.numbered.as_deref(), Some("50"));
        assert_eq!(limits.important.as_deref(), Some("15"));
        assert!(!limits.timeline);
        // Without cleanup there is no limit.
        assert_eq!(parse_limits("NUMBER_LIMIT=\"50\"").numbered, None);
    }
}
