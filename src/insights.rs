//! Readers for the Insights view: most used commands, failed services, orphan packages
//! and the last restic backups.
//!
//! **Command counts keep command names only, never arguments.** History lines are split
//! into commands (at unquoted `|`, `;`, `&&`, `||`, `&`), and of each command only its first
//! word is kept, after skipping leading `VAR=value` assignments and `sudo` (with its
//! options). Shell connectors and wrappers (`and`, `or`, `not`, `time`, `command`, `exec`,
//! `nohup`, `env`) are skipped the same way, so `time make` counts `make`. A name counts
//! only if it is a real command: an executable on `PATH`, a fish function or builtin, a
//! bash builtin, or an alias from `~/.bashrc` / `~/.bash_aliases`. Typos and paths
//! (`./build.sh`) don't count. Nothing else from the history is kept.
//!
//! Sources: `~/.local/share/fish/fish_history` (with times, so activity per day and hour)
//! and `~/.bash_history` (times only when bash wrote `#<seconds>` lines).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{Local, TimeZone, Timelike};
use serde_json::Value;

/// One history entry: the command line and when it ran (seconds since 1970), if known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The whole command line. Only its command names are ever used.
    pub line: String,
    /// When it ran.
    pub when: Option<i64>,
}

/// What the command counts found. Only names and numbers: no arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commands {
    /// Every counted command and how often, most used first (ties by name).
    pub top: Vec<(String, usize)>,
    /// All counted commands.
    pub total: usize,
    /// Commands per day: (days since 1970 in local time, count), oldest first.
    pub per_day: Vec<(i64, usize)>,
    /// Commands per hour of the day (local time), 0-23.
    pub per_hour: [usize; 24],
    /// Which histories were read ("fish", "bash").
    pub sources: Vec<&'static str>,
}

/// Reads the fish and bash histories and counts commands. `None` when neither exists.
pub fn commands() -> Option<Commands> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let mut entries = Vec::new();
    let mut sources = Vec::new();
    let fish = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"))
        .join("fish/fish_history");
    if let Ok(text) = std::fs::read(&fish) {
        entries.extend(parse_fish(&String::from_utf8_lossy(&text)));
        sources.push("fish");
    }
    if let Ok(text) = std::fs::read(home.join(".bash_history")) {
        entries.extend(parse_bash(&String::from_utf8_lossy(&text)));
        sources.push("bash");
    }
    if sources.is_empty() {
        return None;
    }
    let known = known_names(&home);
    let mut counts = count(&entries, &|name: &str| known.contains(name));
    counts.sources = sources;
    Some(counts)
}

/// Parses fish's history: YAML-like `- cmd: <line>` entries, each followed by
/// `  when: <seconds>`.
pub fn parse_fish(text: &str) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.lines() {
        if let Some(cmd) = line.strip_prefix("- cmd: ") {
            entries.push(Entry {
                line: cmd.to_string(),
                when: None,
            });
        } else if let Some(when) = line.strip_prefix("  when: ")
            && let Some(last) = entries.last_mut()
        {
            last.when = when.trim().parse().ok();
        }
    }
    entries
}

/// Parses `~/.bash_history`: one command per line, optionally preceded by a `#<seconds>`
/// line (when `HISTTIMEFORMAT` is set).
pub fn parse_bash(text: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut when = None;
    for line in text.lines() {
        if let Some(stamp) = line.strip_prefix('#')
            && let Ok(secs) = stamp.trim().parse::<i64>()
        {
            when = Some(secs);
            continue;
        }
        if !line.trim().is_empty() {
            entries.push(Entry {
                line: line.to_string(),
                when: when.take(),
            });
        }
    }
    entries
}

/// Counts the command names in `entries` that `is_known` accepts.
pub fn count(entries: &[Entry], is_known: &dyn Fn(&str) -> bool) -> Commands {
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut per_day: HashMap<i64, usize> = HashMap::new();
    let mut per_hour = [0usize; 24];
    let mut total = 0;
    for entry in entries {
        let names: Vec<&str> = command_names(&entry.line)
            .into_iter()
            .filter(|n| is_known(n))
            .collect();
        if names.is_empty() {
            continue;
        }
        let local = entry
            .when
            .and_then(|secs| Local.timestamp_opt(secs, 0).single());
        for name in names {
            *by_name.entry(name.to_string()).or_default() += 1;
            total += 1;
            if let Some(t) = local {
                let day = t.date_naive().signed_duration_since(epoch()).num_days();
                *per_day.entry(day).or_default() += 1;
                per_hour[t.hour() as usize] += 1;
            }
        }
    }
    let mut top: Vec<(String, usize)> = by_name.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut per_day: Vec<(i64, usize)> = per_day.into_iter().collect();
    per_day.sort();
    Commands {
        top,
        total,
        per_day,
        per_hour,
        sources: Vec::new(),
    }
}

/// 1970-01-01, the day numbers' zero.
fn epoch() -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default()
}

/// Today as a day number (days since 1970, local time).
pub fn today_number() -> i64 {
    Local::now()
        .date_naive()
        .signed_duration_since(epoch())
        .num_days()
}

/// Words that start a command but aren't the command: connectors and wrappers.
const PREFIXES: &[&str] = &[
    "sudo", "doas", "and", "or", "not", "time", "command", "builtin", "exec", "nohup", "env", "!",
];

/// The command names in one history line: the first real word of each command in it.
pub fn command_names(line: &str) -> Vec<&str> {
    split_commands(line)
        .into_iter()
        .filter_map(|segment| {
            let mut words = segment.split_whitespace();
            let mut after_prefix = false;
            for word in words.by_ref() {
                // Options of a prefix (`sudo -E`), and leading `VAR=value` assignments.
                if after_prefix && word.starts_with('-') {
                    continue;
                }
                if is_assignment(word) {
                    continue;
                }
                if PREFIXES.contains(&word) {
                    after_prefix = true;
                    continue;
                }
                let name = word.trim_matches(|c| c == '"' || c == '\'');
                // Paths and empty words aren't command names.
                return (!name.is_empty() && !name.contains('/')).then_some(name);
            }
            None
        })
        .collect()
}

/// Whether `word` is a `NAME=value` assignment.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

/// Splits a command line at unquoted `|`, `;`, `&` (which also covers `&&` and `||`),
/// ignoring them inside single or double quotes and after a backslash.
fn split_commands(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '|' | ';' | '&') => {
                parts.push(&line[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&line[start..]);
    parts.into_iter().filter(|p| !p.trim().is_empty()).collect()
}

/// Every name that counts as a real command: executables on PATH, fish functions and
/// builtins, bash builtins and bash aliases.
fn known_names(home: &Path) -> HashSet<String> {
    let mut names: HashSet<String> = BASH_BUILTINS.iter().map(|s| s.to_string()).collect();
    // Executables on PATH.
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if let Ok(entries) = std::fs::read_dir(dir) {
                names.extend(
                    entries
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned()),
                );
            }
        }
    }
    // fish functions (including autoloaded ones and `alias` definitions) and builtins.
    if let Ok(out) = Command::new("fish")
        .args(["-c", "functions -an; builtin -n"])
        .stdin(Stdio::null())
        .output()
    {
        names.extend(
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty()),
        );
    }
    // bash aliases: `alias name=...` lines.
    for file in [".bashrc", ".bash_aliases"] {
        if let Ok(text) = std::fs::read_to_string(home.join(file)) {
            names.extend(parse_aliases(&text));
        }
    }
    names
}

/// The names from `alias name=...` lines.
fn parse_aliases(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("alias "))
        .filter_map(|rest| rest.split_once('='))
        .map(|(name, _)| name.trim().to_string())
        .filter(|n| !n.is_empty() && !n.starts_with('-'))
        .collect()
}

/// bash's builtins, which are commands without being files.
const BASH_BUILTINS: &[&str] = &[
    "alias", "bg", "bind", "break", "builtin", "caller", "cd", "command", "compgen", "complete",
    "continue", "declare", "dirs", "disown", "echo", "enable", "eval", "exec", "exit", "export",
    "fc", "fg", "getopts", "hash", "help", "history", "jobs", "kill", "let", "local", "logout",
    "popd", "printf", "pushd", "pwd", "read", "readonly", "return", "set", "shift", "shopt",
    "source", "suspend", "test", "times", "trap", "type", "typeset", "ulimit", "umask", "unalias",
    "unset", "wait",
];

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_only_without_arguments_prefixes_or_assignments() {
        assert_eq!(command_names("git commit -m 'a | b; c'"), vec!["git"]);
        assert_eq!(
            command_names("FOO=1 BAR=x sudo -E pacman -Syu"),
            vec!["pacman"]
        );
        assert_eq!(
            command_names("cat x | grep y && make; and echo done"),
            vec!["cat", "grep", "make", "echo"]
        );
        assert_eq!(command_names("time nohup ./build.sh"), Vec::<&str>::new());
        assert_eq!(command_names("echo \"a && b\" \\; ls"), vec!["echo"]);
        assert!(command_names("   ").is_empty());
    }

    #[test]
    fn fish_and_bash_histories() {
        let fish = parse_fish(
            "- cmd: ls -la\n  when: 1700000000\n- cmd: git status\n  when: 1700000100\n  paths:\n    - x\n",
        );
        assert_eq!(fish.len(), 2);
        assert_eq!(fish[1].when, Some(1_700_000_100));
        let bash = parse_bash("#1700000000\nls\nvim file\n#notanumber\n");
        assert_eq!(bash[0].when, Some(1_700_000_000));
        assert_eq!(bash[1].when, None);
        assert_eq!(bash[2].line, "#notanumber");
    }

    #[test]
    fn counts_only_known_names_and_keep_no_arguments() {
        let entries = parse_fish(
            "- cmd: git push origin secret-branch\n  when: 1700000000\n\
             - cmd: git status\n  when: 1700003600\n\
             - cmd: gti status\n  when: 1700003600\n\
             - cmd: ls\n",
        );
        let c = count(&entries, &|n| ["git", "ls"].contains(&n));
        assert_eq!(c.top, vec![("git".to_string(), 2), ("ls".to_string(), 1)]);
        assert_eq!(c.total, 3);
        // Only the two timed git entries have a day and hour.
        assert_eq!(c.per_hour.iter().sum::<usize>(), 2);
        assert!(c.per_day.iter().map(|d| d.1).sum::<usize>() == 2);
        // Nothing but names is kept.
        assert!(!format!("{c:?}").contains("secret"));
    }

    #[test]
    fn aliases_assignments_and_failed_units() {
        assert_eq!(
            parse_aliases("alias ll='ls -l'\n  alias gs=\"git status\"\n# alias no"),
            vec!["ll", "gs"]
        );
        assert!(is_assignment("PATH=/x") && !is_assignment("=x") && !is_assignment("a/b=c"));
        let f = parse_failed("foo.service loaded failed failed Foo daemon thing\n", true);
        assert_eq!(f[0].unit, "foo.service");
        assert_eq!(f[0].description, "Foo daemon thing");
        assert!(f[0].user);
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
