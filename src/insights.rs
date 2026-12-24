//! Readers for the Insights view: failed services, orphan packages, the last restic
//! backups, boot time and `.pacnew` / `.pacsave` files.
//!
//! (Command history moved to [`crate::commands`] with the Commands view.)

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

// ---------------------------------------------------------------------------------------
// Failed services.
// ---------------------------------------------------------------------------------------

/// A unit in the failed state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    /// The unit, e.g. "foo.service".
    pub unit: String,
    /// Its description.
    pub description: String,
    /// A user unit (`systemctl --user`) rather than a system one.
    pub user: bool,
}

/// The failed units and the managers' overall states.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Services {
    /// Failed units, system first.
    pub failed: Vec<Failed>,
    /// `systemctl is-system-running` for the system ("running", "degraded"...).
    pub system_state: Option<String>,
    /// The same for the user manager.
    pub user_state: Option<String>,
}

/// Runs `systemctl` with `args` (plus `--user` when `user`), returning stdout. Ignores the
/// exit code, since several of these commands exit non-zero to report a state.
fn systemctl(user: bool, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("systemctl");
    if user {
        cmd.arg("--user");
    }
    let out = cmd
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Lists failed system and user units. `None` without systemd.
pub fn services() -> Option<Services> {
    let mut failed = Vec::new();
    for user in [false, true] {
        let text = systemctl(user, &["--failed", "--no-legend", "--plain", "--full"])?;
        failed.extend(parse_failed(&text, user));
    }
    let state = |user| {
        systemctl(user, &["is-system-running"])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    Some(Services {
        failed,
        system_state: state(false),
        user_state: state(true),
    })
}

/// Parses `systemctl --failed --plain --no-legend` lines: "unit load active sub description".
fn parse_failed(text: &str, user: bool) -> Vec<Failed> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let unit = words.next()?.to_string();
            // Skip LOAD, ACTIVE and SUB; the rest is the description.
            let description = words.skip(3).collect::<Vec<_>>().join(" ");
            Some(Failed {
                unit,
                description,
                user,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// Orphans.
// ---------------------------------------------------------------------------------------

/// A package installed as a dependency that nothing needs any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    /// The package name.
    pub name: String,
    /// Installed size in bytes (0 if unknown).
    pub size: u64,
}

/// `pacman -Qdtq` (exit 1 means none), with sizes from the local database. `None` when
/// pacman isn't there or fails.
pub fn orphans() -> Option<Vec<Orphan>> {
    let out = Command::new("pacman")
        .args(["-Qdtq"])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    match out.status.code() {
        Some(0) | Some(1) => {}
        _ => return None,
    }
    let names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if names.is_empty() {
        return Some(Vec::new());
    }
    let sizes: HashMap<String, u64> = crate::sw::pacman::installed()
        .unwrap_or_default()
        .into_iter()
        .map(|p| (p.name, p.size))
        .collect();
    Some(
        names
            .into_iter()
            .map(|name| Orphan {
                size: sizes.get(&name).copied().unwrap_or(0),
                name,
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------------------
// Backups.
// ---------------------------------------------------------------------------------------

/// One backup unit's last run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Backup {
    /// The configured name, e.g. "restic-backup".
    pub unit: String,
    /// Whether the unit exists (as a user or system unit).
    pub found: bool,
    /// A user unit rather than a system one.
    pub user: bool,
    /// The service's description.
    pub description: String,
    /// When the last run started and ended (seconds since 1970).
    pub started: Option<i64>,
    /// When it ended.
    pub ended: Option<i64>,
    /// Whether the last run succeeded; `None` when no run is on record.
    pub success: Option<bool>,
    /// systemd's word for how it ended ("success", "exit-code", "timeout"...).
    pub result: Option<String>,
    /// Running right now.
    pub running: bool,
    /// The timer's next and last trigger (seconds since 1970).
    pub next: Option<i64>,
    /// When the timer last fired.
    pub last_trigger: Option<i64>,
}

/// Looks up each unit (user first, then system).
pub fn backups(units: &[String]) -> Vec<Backup> {
    units.iter().map(|u| backup(u)).collect()
}

/// One unit's backup record.
fn backup(unit: &str) -> Backup {
    let service = format!("{unit}.service");
    let timer = format!("{unit}.timer");
    let mut b = Backup {
        unit: unit.to_string(),
        ..Backup::default()
    };
    for user in [true, false] {
        let Some(text) = systemctl(
            user,
            &[
                "show",
                &service,
                "--timestamp=unix",
                "-p",
                "LoadState,Description,Result,ActiveState,ExecMainStartTimestamp,ExecMainExitTimestamp,ExecMainStatus",
            ],
        ) else {
            continue;
        };
        let props = parse_props(&text);
        if props.get("LoadState").map(String::as_str) != Some("loaded") {
            continue;
        }
        b.found = true;
        b.user = user;
        b.description = props.get("Description").cloned().unwrap_or_default();
        b.running = matches!(
            props.get("ActiveState").map(String::as_str),
            Some("active" | "activating")
        );
        b.started = props.get("ExecMainStartTimestamp").and_then(|t| unix(t));
        b.ended = props.get("ExecMainExitTimestamp").and_then(|t| unix(t));
        if b.started.is_some() && !b.running {
            let result = props.get("Result").cloned().unwrap_or_default();
            b.success = Some(result == "success");
            b.result = Some(result);
        } else if !b.running {
            // Not run since the service manager started: ask the journal.
            if let Some((ended, ok)) = journal_last_run(user, &service) {
                b.ended = Some(ended);
                b.success = Some(ok);
                b.result = Some(if ok { "success" } else { "failed" }.into());
            }
        }
        // The timer's last and next runs.
        if let Some(json) = systemctl(user, &["list-timers", "--all", "--output=json", &timer]) {
            let (next, last) = parse_timer(&json, &timer);
            b.next = next;
            b.last_trigger = last;
        }
        break;
    }
    b
}

/// `systemctl show` output as a map of property to value.
fn parse_props(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A `--timestamp=unix` value like "@1798048853"; empty means never.
fn unix(text: &str) -> Option<i64> {
    text.strip_prefix('@')?.parse().ok().filter(|t| *t > 0)
}

/// When a system timer next runs, in seconds since 1970.
pub fn next_run(timer: &str) -> Option<i64> {
    let json = systemctl(false, &["list-timers", "--all", "--output=json", timer])?;
    parse_timer(&json, timer).0
}

/// The timer's (next, last) runs in seconds from `list-timers --output=json`, which gives
/// microseconds.
fn parse_timer(json: &str, timer: &str) -> (Option<i64>, Option<i64>) {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(json) else {
        return (None, None);
    };
    let Some(entry) = list
        .iter()
        .find(|e| e.get("unit").and_then(Value::as_str) == Some(timer))
    else {
        return (None, None);
    };
    let secs = |key: &str| {
        entry
            .get(key)
            .and_then(Value::as_i64)
            .filter(|us| *us > 0)
            .map(|us| us / 1_000_000)
    };
    (secs("next"), secs("last"))
}

/// The last finished start job of `service` from the journal: (when, succeeded). Used
/// when systemd hasn't run it since it started, e.g. right after a reboot.
fn journal_last_run(user: bool, service: &str) -> Option<(i64, bool)> {
    let field = if user { "USER_UNIT" } else { "UNIT" };
    let mut cmd = Command::new("journalctl");
    if user {
        cmd.arg("--user");
    }
    let out = cmd
        .args([
            &format!("{field}={service}"),
            "JOB_TYPE=start",
            "-o",
            "json",
            "-r",
            "-n",
            "20",
            "--no-pager",
        ])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    parse_journal(&String::from_utf8_lossy(&out.stdout))
}

/// The newest journal entry with a `JOB_RESULT` (entries are newest first): its time and
/// whether the result was "done".
fn parse_journal(text: &str) -> Option<(i64, bool)> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find_map(|v| {
            let result = v.get("JOB_RESULT")?.as_str()?;
            let micros: i64 = v.get("__REALTIME_TIMESTAMP")?.as_str()?.parse().ok()?;
            Some((micros / 1_000_000, result == "done"))
        })
}

// ---------------------------------------------------------------------------------------
// Boot time.
// ---------------------------------------------------------------------------------------

/// How long the last boot took, from `systemd-analyze`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Boot {
    /// The stages in order ("firmware", "loader", "kernel", "initrd", "userspace") and
    /// their seconds. Firmware and loader only show on UEFI systems that report them.
    pub stages: Vec<(String, f64)>,
    /// The whole boot, in seconds.
    pub total: f64,
    /// The slowest services to start (`systemd-analyze blame`), slowest first. Only
    /// `.service` units, and none named after a device path: those names carry disk
    /// serial numbers and UUIDs.
    pub slowest: Vec<(String, f64)>,
}

/// Runs `systemd-analyze` and `systemd-analyze blame`. `None` when systemd-analyze is
/// missing or the boot hasn't finished yet.
pub fn boot() -> Option<Boot> {
    let run = |args: &[&str]| {
        Command::new("systemd-analyze")
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    let mut boot = parse_startup(&run(&[])?)?;
    if let Some(blame) = run(&["blame", "--no-pager"]) {
        boot.slowest = parse_blame(&blame);
    }
    Some(boot)
}

/// Parses "Startup finished in 29.6s (firmware) + 6.5s (loader) + ... = 1min 46.6s".
fn parse_startup(text: &str) -> Option<Boot> {
    let line = text
        .lines()
        .find(|l| l.starts_with("Startup finished in "))?;
    let rest = line.strip_prefix("Startup finished in ")?;
    let (parts, total) = rest.rsplit_once(" = ")?;
    let stages = parts
        .split(" + ")
        .filter_map(|p| {
            let (time, name) = p.trim().rsplit_once(" (")?;
            Some((name.trim_end_matches(')').to_string(), seconds(time)?))
        })
        .collect();
    Some(Boot {
        stages,
        total: seconds(total.trim())?,
        slowest: Vec::new(),
    })
}

/// Parses `systemd-analyze blame` lines ("4.123s foo.service"), keeping services only.
fn parse_blame(text: &str) -> Vec<(String, f64)> {
    text.lines()
        .filter_map(|l| {
            let (time, unit) = l.trim().rsplit_once(' ')?;
            // Units named after a device path (`systemd-fsck@dev-disk-by\x2duuid-…`) carry
            // disk IDs, so they're left out like the device units.
            (unit.ends_with(".service") && !unit.contains("\\x2d"))
                .then(|| Some((unit.to_string(), seconds(time.trim())?)))
                .flatten()
        })
        .collect()
}

/// systemd's durations ("1min 4.564s", "350ms", "1h 2min 3.1s") in seconds.
fn seconds(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut any = false;
    for part in text.split_whitespace() {
        let split = part.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        let (number, unit) = part.split_at(split);
        let n: f64 = number.parse().ok()?;
        total += n * match unit {
            "us" | "µs" => 0.000_001,
            "ms" => 0.001,
            "s" => 1.0,
            "min" => 60.0,
            "h" => 3600.0,
            "d" => 86_400.0,
            _ => return None,
        };
        any = true;
    }
    any.then_some(total)
}

// ---------------------------------------------------------------------------------------
// .pacnew and .pacsave files.
// ---------------------------------------------------------------------------------------

/// A config file pacman left beside the one in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pacnew {
    /// The file, e.g. "/etc/pacman.conf.pacnew".
    pub path: String,
    /// When it was written (seconds since 1970).
    pub modified: i64,
}

/// Finds `.pacnew` and `.pacsave` files under `/etc`, newest first. Folders that can't be
/// read are skipped; links aren't followed.
pub fn pacnew() -> Vec<Pacnew> {
    let mut found = Vec::new();
    walk(Path::new("/etc"), 0, &mut found);
    found.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.path.cmp(&b.path))
    });
    found
}

/// Adds the `.pacnew`/`.pacsave` files in `dir` (and below, up to 8 levels) to `out`.
fn walk(dir: &Path, depth: u32, out: &mut Vec<Pacnew>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path: PathBuf = entry.path();
        if kind.is_dir() && depth < 8 {
            walk(&path, depth + 1, out);
        } else if kind.is_file() && is_pacnew(&path) {
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push(Pacnew {
                path: path.to_string_lossy().into_owned(),
                modified,
            });
        }
    }
}

/// Whether `path` ends in `.pacnew` or `.pacsave` (pacsave may carry a number: `.pacsave.1`).
fn is_pacnew(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    name.ends_with(".pacnew") || name.ends_with(".pacsave") || name.contains(".pacsave.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_units() {
        let f = parse_failed("foo.service loaded failed failed Foo daemon thing\n", true);
        assert_eq!(f[0].unit, "foo.service");
        assert_eq!(f[0].description, "Foo daemon thing");
        assert!(f[0].user);
    }

    #[test]
    fn boot_times() {
        let boot = parse_startup(
            "Startup finished in 29.600s (firmware) + 6.511s (loader) + 2.871s (kernel) + 1min 4.564s (initrd) + 3.065s (userspace) = 1min 46.612s \ngraphical.target reached after 3.065s in userspace.\n",
        )
        .unwrap();
        assert_eq!(boot.stages.len(), 5);
        assert_eq!(boot.stages[3].0, "initrd");
        assert!((boot.stages[3].1 - 64.564).abs() < 1e-9);
        assert!((boot.total - 106.612).abs() < 1e-9);
        let blame = parse_blame(
            "1min 15.636s dev-nvme2n1.device\n  4.1s foo.service\n 350ms bar.service\n 29ms systemd-fsck@dev-disk-by\\x2duuid-1234.service\n",
        );
        let names: Vec<&str> = blame.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["foo.service", "bar.service"]);
        assert!((blame[1].1 - 0.35).abs() < 1e-9);
        assert_eq!(seconds("1h 2min 3s"), Some(3723.0));
        assert_eq!(seconds("junk"), None);
        assert!(parse_startup("Bootup is not yet finished").is_none());
    }

    #[test]
    fn pacnew_names() {
        assert!(is_pacnew(Path::new("/etc/pacman.conf.pacnew")));
        assert!(is_pacnew(Path::new("/etc/x.pacsave.1")));
        assert!(!is_pacnew(Path::new("/etc/pacman.conf")));
    }

    #[test]
    fn timer_and_journal_parsing() {
        let json = r#"[{"next":1798135253696126,"last":1798048853695371,"unit":"restic-backup.timer"},{"next":0,"last":0,"unit":"other.timer"}]"#;
        assert_eq!(
            parse_timer(json, "restic-backup.timer"),
            (Some(1_798_135_253), Some(1_798_048_853))
        );
        assert_eq!(parse_timer(json, "other.timer"), (None, None));
        let journal = "{\"MESSAGE\":\"Starting\",\"__REALTIME_TIMESTAMP\":\"1798048853696149\"}\n\
                       {\"JOB_RESULT\":\"failed\",\"__REALTIME_TIMESTAMP\":\"1798048862316765\"}\n";
        assert_eq!(parse_journal(journal), Some((1_798_048_862, false)));
        assert_eq!(unix("@1798048853"), Some(1_798_048_853));
        assert_eq!(unix(""), None);
    }
}
