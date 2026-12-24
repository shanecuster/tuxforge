//! Shell history for the Commands view: most used commands, subcommands, alias
//! suggestions, commands new this week, activity, and recent history.
//!
//! **Names only by default.** [`stats`] reads the histories and keeps only command names,
//! a few known tools' subcommand names (`git status`), counts and times; every line is
//! dropped as soon as its names are taken. Full lines are read only by [`full_lines`],
//! which the view calls while you have asked to see them (and never in screenshot mode).
//! Nothing from the history is ever written to disk or cached between runs.
//!
//! **What counts as a command.** Lines are split into commands at unquoted `|`, `;` and
//! `&` (so `&&` and `||` too). Of each command the first word counts, after skipping
//! leading `VAR=value` assignments, `sudo` (with its options) and wrappers (`and`, `or`,
//! `not`, `time`, `command`, `exec`, `nohup`, `env`), so `time make` counts `make`. It
//! counts only if it is a real command: an executable on `PATH`, a fish function or
//! builtin, a bash builtin, or an alias from `~/.bashrc` / `~/.bash_aliases`. Typos and
//! paths (`./build.sh`) don't.
//!
//! **Subcommands** are kept only for tools built around them (git, cargo, systemctl...),
//! and only when the next word looks like a subcommand name (lowercase letters, digits and
//! dashes, up to 20 characters), so file names and other arguments never get through.
//!
//! Sources: `~/.local/share/fish/fish_history` (with times) and `~/.bash_history` (times
//! only when bash wrote `#<seconds>` lines).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{Local, TimeZone, Timelike};

/// One history entry: the command line and when it ran (seconds since 1970), if known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The whole command line.
    pub line: String,
    /// When it ran.
    pub when: Option<i64>,
}

/// One recent history entry, names only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    /// The command names in the line, in order ("cat", "grep").
    pub names: Vec<String>,
    /// When it ran.
    pub when: Option<i64>,
}

/// A suggested alias for something typed often.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The short name, e.g. "gst".
    pub alias: String,
    /// What it would stand for, e.g. "git status".
    pub expands: String,
    /// How many times it was typed.
    pub uses: usize,
    /// Keystrokes it would have saved over all those uses.
    pub saves: usize,
}

/// A command first used in the last seven days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct New {
    /// The command name.
    pub name: String,
    /// When it was first used (seconds since 1970).
    pub first: i64,
    /// How many times it has been used since.
    pub uses: usize,
}

/// Everything the Commands view shows by default. Names and numbers only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Every counted command and how often, most used first (ties by name).
    pub top: Vec<(String, usize)>,
    /// All counted commands.
    pub total: usize,
    /// "tool subcommand" and how often, most used first.
    pub subcommands: Vec<(String, usize)>,
    /// Alias suggestions, most keystrokes saved first.
    pub suggestions: Vec<Suggestion>,
    /// Commands first used in the last seven days, newest first.
    pub new: Vec<New>,
    /// The latest history entries, newest first, names only.
    pub recent: Vec<Recent>,
    /// Commands per day: (days since 1970 in local time, count), oldest first.
    pub per_day: Vec<(i64, usize)>,
    /// Commands per hour of the day (local time), 0-23.
    pub per_hour: [usize; 24],
    /// Which histories were read ("fish", "bash").
    pub sources: Vec<&'static str>,
}

/// How many recent entries [`Stats::recent`] keeps.
pub const RECENT: usize = 500;

/// How many alias suggestions are made.
const SUGGESTIONS: usize = 8;

/// Reads the histories and works out the statistics, keeping names only. `None` when
/// there is no fish or bash history.
pub fn stats() -> Option<Stats> {
    let (entries, sources) = read_entries()?;
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let known = known_names(&home);
    let mut stats = analyse(&entries, &|n: &str| known.contains(n), now());
    stats.sources = sources;
    // `entries`, the only copy of the full lines, is dropped here.
    Some(stats)
}

/// The latest `limit` history entries with their full lines, newest first. Only called
/// while full lines are shown; the caller drops them when they're hidden again.
pub fn full_lines(limit: usize) -> Vec<Entry> {
    let Some((mut entries, _)) = read_entries() else {
        return Vec::new();
    };
    sort_by_time(&mut entries);
    entries.into_iter().rev().take(limit).collect()
}

/// When the fish or bash history last changed (the later of the two), so callers can skip
/// re-reading an unchanged history. One `stat` per file.
pub fn history_changed() -> Option<std::time::SystemTime> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let fish = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"))
        .join("fish/fish_history");
    [fish, home.join(".bash_history")]
        .iter()
        .filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .max()
}

/// Now, in seconds since 1970.
fn now() -> i64 {
    Local::now().timestamp()
}

/// Reads fish's and bash's histories, if there are any.
fn read_entries() -> Option<(Vec<Entry>, Vec<&'static str>)> {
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
    (!sources.is_empty()).then_some((entries, sources))
}

/// Orders entries oldest first: untimed ones (bash without times) before timed ones, each
/// group keeping its file order.
fn sort_by_time(entries: &mut [Entry]) {
    entries.sort_by_key(|e| e.when.unwrap_or(i64::MIN));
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

/// Works out the statistics from `entries`, counting names that `is_known` accepts, with
/// `now` (seconds since 1970) for "new this week".
pub fn analyse(entries: &[Entry], is_known: &dyn Fn(&str) -> bool, now: i64) -> Stats {
    let mut by_name: HashMap<String, usize> = HashMap::new();
    let mut by_sub: HashMap<String, usize> = HashMap::new();
    let mut per_day: HashMap<i64, usize> = HashMap::new();
    let mut per_hour = [0usize; 24];
    // First use and uses this week per name; names seen without a time can't be new.
    let mut first: HashMap<String, i64> = HashMap::new();
    let mut untimed: HashSet<String> = HashSet::new();
    let mut this_week: HashMap<String, usize> = HashMap::new();
    let week_ago = now - 7 * 86_400;
    let mut total = 0;

    let mut ordered: Vec<&Entry> = entries.iter().collect();
    ordered.sort_by_key(|e| e.when.unwrap_or(i64::MIN));
    let mut recent = Vec::new();

    for entry in &ordered {
        let commands: Vec<(&str, Option<&str>)> = commands_in(&entry.line)
            .into_iter()
            .filter(|(n, _)| is_known(n))
            .collect();
        if commands.is_empty() {
            continue;
        }
        let local = entry
            .when
            .and_then(|secs| Local.timestamp_opt(secs, 0).single());
        for (name, sub) in &commands {
            *by_name.entry(name.to_string()).or_default() += 1;
            total += 1;
            if let Some(sub) = sub {
                *by_sub.entry(format!("{name} {sub}")).or_default() += 1;
            }
            match entry.when {
                Some(t) => {
                    first.entry(name.to_string()).or_insert(t);
                    if t >= week_ago {
                        *this_week.entry(name.to_string()).or_default() += 1;
                    }
                }
                None => {
                    untimed.insert(name.to_string());
                }
            }
            if let Some(t) = local {
                let day = t.date_naive().signed_duration_since(epoch()).num_days();
                *per_day.entry(day).or_default() += 1;
                per_hour[t.hour() as usize] += 1;
            }
        }
        recent.push(Recent {
            names: commands.iter().map(|(n, _)| n.to_string()).collect(),
            when: entry.when,
        });
    }

    let top = ranked(by_name);
    let subcommands = ranked(by_sub);
    let suggestions = suggest(&top, &subcommands, is_known);
    let mut new: Vec<New> = first
        .into_iter()
        .filter(|(name, t)| *t >= week_ago && !untimed.contains(name))
        .map(|(name, first)| New {
            uses: this_week.get(&name).copied().unwrap_or(0),
            name,
            first,
        })
        .collect();
    new.sort_by(|a, b| b.first.cmp(&a.first).then_with(|| a.name.cmp(&b.name)));
    let mut per_day: Vec<(i64, usize)> = per_day.into_iter().collect();
    per_day.sort();
    recent.reverse();
    recent.truncate(RECENT);
    Stats {
        top,
        total,
        subcommands,
        suggestions,
        new,
        recent,
        per_day,
        per_hour,
        sources: Vec::new(),
    }
}

/// Counts as a list, most first, ties by name.
fn ranked(counts: HashMap<String, usize>) -> Vec<(String, usize)> {
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list
}

/// Alias suggestions: subcommands typed at least 10 times, and long command names (7+
/// letters) typed at least 15 times, ranked by the keystrokes a short alias would save.
/// An alias is never a name that already means something (`gs` is Ghostscript, so
/// `git status` gets `gst`).
fn suggest(
    top: &[(String, usize)],
    subcommands: &[(String, usize)],
    is_known: &dyn Fn(&str) -> bool,
) -> Vec<Suggestion> {
    let candidates = subcommands
        .iter()
        .filter(|(_, n)| *n >= 10)
        .chain(top.iter().filter(|(name, n)| *n >= 15 && name.len() >= 7));
    let mut list: Vec<(String, usize)> = candidates.cloned().collect();
    // Most typed first, so they get the shortest free names.
    list.sort_by_key(|(text, n)| std::cmp::Reverse(n * text.len()));
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (text, uses) in list {
        let Some(alias) = alias_for(&text, &|a| is_known(a) || taken.contains(a)) else {
            continue;
        };
        if alias.len() + 1 >= text.len() {
            continue;
        }
        taken.insert(alias.clone());
        out.push(Suggestion {
            saves: (text.len() - alias.len()) * uses,
            alias,
            expands: text,
            uses,
        });
    }
    out.sort_by(|a, b| b.saves.cmp(&a.saves).then_with(|| a.alias.cmp(&b.alias)));
    out.truncate(SUGGESTIONS);
    out
}

/// A short, unused name for `text`: the first letter of each word ("git status" → "gs"),
/// then longer versions using more of the last word ("gst", "gsta") until one is free. A
/// single word starts from its first two letters. `None` if nothing up to 5 letters is free.
fn alias_for(text: &str, taken: &dyn Fn(&str) -> bool) -> Option<String> {
    let words: Vec<&str> = text
        .split([' ', '-', '_'])
        .filter(|w| !w.is_empty())
        .collect();
    let (stem, last) = match words.as_slice() {
        [] => return None,
        [one] => (String::new(), *one),
        [rest @ .., last] => (
            rest.iter().filter_map(|w| w.chars().next()).collect(),
            *last,
        ),
    };
    let start = if stem.is_empty() { 2 } else { 1 };
    (start..=last.chars().count())
        .map(|n| format!("{stem}{}", last.chars().take(n).collect::<String>()))
        .map(|a| a.to_lowercase())
        .filter(|a| a.len() <= 5 && a.chars().all(|c| c.is_ascii_alphanumeric()))
        .find(|a| !taken(a))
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

/// Tools whose second word is a subcommand worth counting.
const SUBCOMMAND_TOOLS: &[&str] = &[
    "git",
    "cargo",
    "systemctl",
    "docker",
    "podman",
    "npm",
    "pnpm",
    "yarn",
    "flatpak",
    "go",
    "gh",
    "kubectl",
    "rustup",
    "pip",
    "uv",
    "apt",
    "dnf",
    "zypper",
    "brew",
    "snap",
    "nmcli",
    "ip",
    "tmux",
    "adb",
    "restic",
    "btrfs",
    "snapper",
    "tailscale",
    "bun",
    "deno",
    "just",
    "make",
    "journalctl",
    "bluetoothctl",
    "zellij",
    "hyprctl",
    "nix",
    "distrobox",
    "toolbox",
];

/// Whether `word` looks like a subcommand name: lowercase letters, digits and dashes,
/// starting with a letter, at most 20 characters.
fn is_subcommand(word: &str) -> bool {
    word.len() <= 20
        && word.starts_with(|c: char| c.is_ascii_lowercase())
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The command names in one history line, each with its subcommand when it's one of the
/// [`SUBCOMMAND_TOOLS`] and the next word looks like a subcommand name.
pub fn commands_in(line: &str) -> Vec<(&str, Option<&str>)> {
    split_commands(line)
        .into_iter()
        .filter_map(|segment| {
            let mut words = segment.split_whitespace();
            let mut after_prefix = false;
            while let Some(word) = words.next() {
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
                if name.is_empty() || name.contains('/') {
                    return None;
                }
                let sub = if SUBCOMMAND_TOOLS.contains(&name) {
                    words.next().filter(|w| is_subcommand(w))
                } else {
                    None
                };
                return Some((name, sub));
            }
            None
        })
        .collect()
}

/// The command names in one history line: the first real word of each command in it.
pub fn command_names(line: &str) -> Vec<&str> {
    commands_in(line).into_iter().map(|(n, _)| n).collect()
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
    fn subcommands_only_for_known_tools_and_safe_words() {
        assert_eq!(commands_in("git status"), vec![("git", Some("status"))]);
        assert_eq!(commands_in("git -C x log"), vec![("git", None)]);
        assert_eq!(
            commands_in("cargo build --release"),
            vec![("cargo", Some("build"))]
        );
        // Not a subcommand tool, or not a subcommand-looking word.
        assert_eq!(commands_in("vim notes.txt"), vec![("vim", None)]);
        assert_eq!(commands_in("git Secret.txt"), vec![("git", None)]);
        assert_eq!(commands_in("systemctl ~/x"), vec![("systemctl", None)]);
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

    /// Timed entries for tests.
    fn timed(lines: &[(&str, i64)]) -> Vec<Entry> {
        lines
            .iter()
            .map(|(l, t)| Entry {
                line: l.to_string(),
                when: Some(*t),
            })
            .collect()
    }

    #[test]
    fn statistics_keep_names_and_never_arguments() {
        let now = 1_800_000_000;
        let mut entries = timed(&[
            ("git push origin secret-branch", now - 30 * 86_400),
            ("git status", now - 3600),
            ("gti status", now - 3600),
            ("newtool --flag", now - 2 * 86_400),
        ]);
        entries.push(Entry {
            line: "ls".into(),
            when: None,
        });
        let known = |n: &str| ["git", "ls", "newtool"].contains(&n);
        let s = analyse(&entries, &known, now);
        assert_eq!(s.top[0], ("git".to_string(), 2));
        assert_eq!(s.total, 4);
        assert_eq!(
            s.subcommands,
            vec![("git push".to_string(), 1), ("git status".to_string(), 1)]
        );
        // newtool is new; git was used a month ago; ls has no time so can't be new.
        assert_eq!(s.new.len(), 1);
        assert_eq!(s.new[0].name, "newtool");
        // Recent: newest first, names only.
        assert_eq!(s.recent[0].names, vec!["git"]);
        assert_eq!(s.recent.last().unwrap().names, vec!["ls"]);
        // Nothing but names is kept.
        let all = format!("{s:?}");
        assert!(!all.contains("secret") && !all.contains("origin") && !all.contains("flag"));
    }

    #[test]
    fn alias_suggestions_avoid_existing_names() {
        let known = |n: &str| n == "gs";
        assert_eq!(alias_for("git status", &known).as_deref(), Some("gst"));
        assert_eq!(alias_for("systemctl", &|_| false).as_deref(), Some("sy"));
        assert_eq!(alias_for("cargo build", &|_| false).as_deref(), Some("cb"));
        let subs = vec![("git status".to_string(), 40), ("git log".to_string(), 3)];
        let top = vec![("journalctl".to_string(), 20), ("ls".to_string(), 99)];
        let s = suggest(&top, &subs, &known);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].alias, "gst");
        assert_eq!(s[0].saves, (10 - 3) * 40);
        assert_eq!(s[1].expands, "journalctl");
    }

    #[test]
    fn aliases_and_assignments() {
        assert_eq!(
            parse_aliases("alias ll='ls -l'\n  alias gs=\"git status\"\n# alias no"),
            vec!["ll", "gs"]
        );
        assert!(is_assignment("PATH=/x") && !is_assignment("=x") && !is_assignment("a/b=c"));
    }

    #[test]
    fn full_lines_are_newest_first() {
        let mut e = timed(&[("b", 2), ("a", 1)]);
        sort_by_time(&mut e);
        assert_eq!(e[0].line, "a");
    }
}
