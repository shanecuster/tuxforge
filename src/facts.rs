//! Small facts about the running system, read straight from the kernel and the environment,
//! plus the formatting helpers the panels share.
//!
//! Every reader returns `Option`: `None` means "not available" (a missing file, an unset
//! variable), and the panel says so instead of failing. Readers are split from the parsing
//! so the parsing can be tested with fixed text.

use std::time::{Duration, SystemTime};

use chrono::{DateTime, Datelike, Local, NaiveDate};

/// The running kernel's release, e.g. "7.4.0-2-cachyos".
pub fn kernel() -> Option<String> {
    read_trimmed("/proc/sys/kernel/osrelease")
}

/// How long the system has been up, from the first number in `/proc/uptime`.
pub fn uptime() -> Option<Duration> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    parse_uptime(&text)
}

/// Parses `/proc/uptime` ("12345.67 98765.43": seconds up, then idle time).
fn parse_uptime(text: &str) -> Option<Duration> {
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_secs_f64(seconds.max(0.0)))
}

/// The desktop or window manager and the session type, e.g. "Hyprland (Wayland)".
///
/// Uses the variables desktop sessions set: `XDG_CURRENT_DESKTOP` (may be a `:` list, of
/// which the first is the main one), then `XDG_SESSION_DESKTOP`, then `DESKTOP_SESSION`.
pub fn desktop() -> Option<String> {
    let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let name = var("XDG_CURRENT_DESKTOP")
        .or_else(|| var("XDG_SESSION_DESKTOP"))
        .or_else(|| var("DESKTOP_SESSION"))?;
    let name = name.split(':').next().unwrap_or(&name).trim().to_string();
    Some(match var("XDG_SESSION_TYPE").as_deref() {
        Some("wayland") => format!("{name} (Wayland)"),
        Some("x11") => format!("{name} (X11)"),
        _ => name,
    })
}

/// The CPU's model name and thread count, e.g. "AMD Ryzen 9 9950X (32 threads)".
pub fn cpu_model() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    parse_cpu_model(&text)
}

/// Parses `/proc/cpuinfo`: the first `model name` line, and one `processor` line per
/// hardware thread. (ARM machines may have no `model name`; then this says "not available".)
fn parse_cpu_model(text: &str) -> Option<String> {
    let model = text
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" "))?;
    let threads = text.lines().filter(|l| l.starts_with("processor")).count();
    Some(if threads > 0 {
        format!("{model} ({threads} threads)")
    } else {
        model
    })
}

/// Roughly when this OS was installed, and how that was worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Installed {
    /// The install date (local time).
    pub date: NaiveDate,
    /// Where the date came from, shown so you know it's an estimate.
    pub source: &'static str,
}

/// The install date: when `/` was created if the filesystem records it (btrfs, ext4 and xfs
/// do), otherwise the first entry in `/var/log/pacman.log`.
pub fn installed() -> Option<Installed> {
    let from_root = std::fs::metadata("/")
        .and_then(|m| m.created())
        .ok()
        .map(|t: SystemTime| DateTime::<Local>::from(t).date_naive());
    if let Some(date) = from_root {
        return Some(Installed {
            date,
            source: "root filesystem",
        });
    }
    // Only the start of the log is needed, but it's a plain text file; reading it whole
    // happens once per refresh, not every tick.
    let log = std::fs::read_to_string("/var/log/pacman.log").ok()?;
    Some(Installed {
        date: parse_pacman_log_start(&log)?,
        source: "pacman.log",
    })
}

/// The date of the first `[YYYY-MM-DD...]` entry in a pacman log.
fn parse_pacman_log_start(log: &str) -> Option<NaiveDate> {
    let first = log.lines().find(|l| l.starts_with('['))?;
    // The first 10 characters after `[` are the date, in both the old "[2019-01-02 10:00]"
    // and the new "[2019-01-02T10:00:00+0000]" formats.
    let date = first.get(1..11)?;
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// A duration as its two largest units: "45s", "12m", "5h 54m", "3d 4h".
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    let (days, hours, minutes) = (s / 86_400, s / 3_600 % 24, s / 60 % 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{s}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// The time from `from` to `to` in words: "12 days", "5 months", "1 year, 2 months".
pub fn format_age(from: NaiveDate, to: NaiveDate) -> String {
    // Whole calendar months between the dates; a month only counts once its day is reached.
    let mut months = (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32;
    if to.day() < from.day() {
        months -= 1;
    }
    let plural = |n: i64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    if months < 1 {
        return plural((to - from).num_days().max(0), "day");
    }
    let (years, months) = (i64::from(months / 12), i64::from(months % 12));
    match (years, months) {
        (0, m) => plural(m, "month"),
        (y, 0) => plural(y, "year"),
        (y, m) => format!("{}, {}", plural(y, "year"), plural(m, "month")),
    }
}

/// A byte count in binary units with one decimal: "512 B", "13.5 GiB", "3.6 TiB".
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A file's contents with surrounding whitespace removed, or `None` if it can't be read or
/// is empty.
fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A date, for short tests.
    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn uptime_reads_the_first_number() {
        assert_eq!(
            parse_uptime("21240.52 600000.1\n"),
            Some(Duration::from_secs_f64(21240.52))
        );
        assert_eq!(parse_uptime("junk"), None);
    }

    #[test]
    fn cpu_model_counts_threads() {
        let text = "processor\t: 0\nmodel name\t: AMD  Ryzen 9 9950X 16-Core Processor\n\n\
                    processor\t: 1\nmodel name\t: AMD  Ryzen 9 9950X 16-Core Processor\n";
        assert_eq!(
            parse_cpu_model(text).as_deref(),
            Some("AMD Ryzen 9 9950X 16-Core Processor (2 threads)")
        );
        assert_eq!(parse_cpu_model("processor : 0\n"), None);
    }

    #[test]
    fn pacman_log_start_in_both_formats() {
        let new = "[2026-07-18T19:27:15-0400] [PACMAN] Running 'pacman -Sy'\n[2026-07-19T...";
        assert_eq!(parse_pacman_log_start(new), Some(d(2026, 7, 18)));
        let old = "[2019-01-02 10:00] [PACMAN] synchronizing\n";
        assert_eq!(parse_pacman_log_start(old), Some(d(2019, 1, 2)));
        assert_eq!(parse_pacman_log_start("nothing"), None);
    }

    #[test]
    fn durations_show_two_units() {
        let s = Duration::from_secs;
        assert_eq!(format_duration(s(45)), "45s");
        assert_eq!(format_duration(s(12 * 60)), "12m");
        assert_eq!(format_duration(s(5 * 3600 + 54 * 60)), "5h 54m");
        assert_eq!(format_duration(s(3 * 86_400 + 4 * 3600 + 59)), "3d 4h");
    }

    #[test]
    fn ages_in_days_months_and_years() {
        assert_eq!(format_age(d(2026, 7, 18), d(2026, 7, 30)), "12 days");
        assert_eq!(format_age(d(2026, 7, 18), d(2026, 8, 17)), "30 days");
        assert_eq!(format_age(d(2026, 7, 18), d(2026, 8, 18)), "1 month");
        assert_eq!(format_age(d(2026, 7, 18), d(2026, 12, 23)), "5 months");
        assert_eq!(format_age(d(2025, 7, 18), d(2026, 7, 18)), "1 year");
        assert_eq!(
            format_age(d(2023, 1, 1), d(2026, 3, 5)),
            "3 years, 2 months"
        );
    }

    #[test]
    fn bytes_in_binary_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(13_500_000_000), "12.6 GiB");
        assert_eq!(format_bytes(4_000_787_030_016), "3.6 TiB");
    }
}
