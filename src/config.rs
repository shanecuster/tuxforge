//! Settings kept in `~/.config/tuxforge/tuxforge.conf`.
//!
//! Format, one `key = value` per line; blank lines and `#` comments are ignored:
//! ```text
//! theme = Everforest
//! restic_units = restic-backup, restic-backup-offsite
//! public_ip = off
//! ```
//!
//! The file is meant to be edited by hand, so when the app saves a choice (today only the
//! theme) it rewrites just that one line and leaves every other line, comment included,
//! exactly as it was. Unknown keys and bad values are ignored, so a file from an older or
//! newer version never stops the app from starting.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::theme;

/// The restic systemd units checked by default (the `.timer` and `.service` share a name).
pub const DEFAULT_RESTIC_UNITS: [&str; 2] = ["restic-backup", "restic-backup-offsite"];

/// Everything tuxforge reads from `tuxforge.conf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Theme name, looked up in [`theme::THEMES`]. Unknown names fall back to the default.
    pub theme: String,
    /// The restic units whose last run and result the Insights view shows.
    pub restic_units: Vec<String>,
    /// Whether the Hardware view may look up the public IP address. This contacts an
    /// outside service, so it is off unless turned on here.
    pub public_ip: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: theme::DEFAULT_THEME.to_string(),
            restic_units: DEFAULT_RESTIC_UNITS.iter().map(|u| u.to_string()).collect(),
            public_ip: false,
        }
    }
}

impl Config {
    /// Parses the text of a `tuxforge.conf`. Anything missing keeps its default.
    pub fn parse(text: &str) -> Config {
        let mut config = Config::default();
        for (key, value) in entries(text) {
            match key {
                "theme" if !value.is_empty() => config.theme = value.to_string(),
                "restic_units" => {
                    // A comma-separated list; an empty value means "check no units".
                    config.restic_units = value
                        .split(',')
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                "public_ip" => match value.to_lowercase().as_str() {
                    "on" | "true" | "yes" => config.public_ip = true,
                    "off" | "false" | "no" => config.public_ip = false,
                    _ => {}
                },
                _ => {}
            }
        }
        config
    }

    /// Loads the config from `path`. A missing file just means the defaults.
    pub fn load(path: &Path) -> Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Config::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
}

/// Splits config text into `(key, value)` pairs, skipping blanks, comments and lines with
/// no `=`. Both sides are trimmed.
fn entries(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim(), value.trim()))
}

/// The text a new `tuxforge.conf` starts with, so a first save also documents the options.
const TEMPLATE: &str = "\
# tuxforge settings. Edit freely; the app only rewrites the `theme` line.
#
# theme: one of Everforest, Dracula, Gruvbox, Catppuccin Mocha, Nord,
#   Solarized Dark, Tokyo Night, Catppuccin Macchiato (or pick with `t`).
# restic_units: comma-separated systemd units whose last backup run is shown.
# public_ip: on/off. `on` lets tuxforge ask an outside service for your public IP.
theme = Everforest
restic_units = restic-backup, restic-backup-offsite
public_ip = off
";

/// Returns `text` with `key`'s value set to `value`. The first line for that key is
/// rewritten in place (later duplicates are left alone); if there is none, a line is
/// appended. Every other line is kept byte for byte.
pub fn set_value(text: &str, key: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len() + key.len() + value.len() + 4);
    let mut replaced = false;
    for line in text.lines() {
        // Does this line set `key`? (Comments never do.)
        let trimmed = line.trim();
        let is_key = !trimmed.starts_with('#')
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim() == key);
        if is_key && !replaced {
            out.push_str(&format!("{key} = {value}"));
            replaced = true;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    if !replaced {
        out.push_str(&format!("{key} = {value}\n"));
    }
    out
}

/// Saves `value` for `key` in the file at `path`, creating the file (from [`TEMPLATE`]) and
/// its folder if needed.
pub fn save_value(path: &Path, key: &str, value: &str) -> Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => TEMPLATE.to_string(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, set_value(&text, key, value))
        .with_context(|| format!("writing {}", path.display()))
}

/// `~/.config/tuxforge/tuxforge.conf`, honouring `$XDG_CONFIG_HOME` when it is set.
pub fn default_path() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config").join("tuxforge/tuxforge.conf")
}

/// `~/.cache/tuxforge`, honouring `$XDG_CACHE_HOME`. Holds `memory.txt` and
/// `snapshots.txt` (see PLAN.md).
pub fn cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache").join("tuxforge")
}

/// The folder named by the XDG variable `var` if it is set to an absolute path, otherwise
/// `$HOME/<fallback>`.
fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(dir) if dir.is_absolute() => dir,
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_gives_the_defaults() {
        let c = Config::parse("");
        assert_eq!(c, Config::default());
        assert_eq!(c.theme, "Everforest");
        assert_eq!(c.restic_units, ["restic-backup", "restic-backup-offsite"]);
        assert!(!c.public_ip);
    }

    #[test]
    fn parse_reads_every_key_and_ignores_junk() {
        let c = Config::parse(
            "# hi\ntheme = Nord\nrestic_units = a , b,,c\npublic_ip = ON\nwhat = 1\nnonsense\n",
        );
        assert_eq!(c.theme, "Nord");
        assert_eq!(c.restic_units, ["a", "b", "c"]);
        assert!(c.public_ip);
    }

    #[test]
    fn empty_restic_units_means_none() {
        assert!(Config::parse("restic_units =\n").restic_units.is_empty());
    }

    #[test]
    fn the_template_parses_to_the_defaults() {
        assert_eq!(Config::parse(TEMPLATE), Config::default());
    }

    #[test]
    fn set_value_replaces_only_the_key_line() {
        let text = "# theme = old comment\ntheme = Nord\nrestic_units = x\n";
        let out = set_value(text, "theme", "Dracula");
        assert_eq!(
            out,
            "# theme = old comment\ntheme = Dracula\nrestic_units = x\n"
        );
    }

    #[test]
    fn set_value_appends_a_missing_key() {
        assert_eq!(set_value("a = 1", "theme", "Nord"), "a = 1\ntheme = Nord\n");
    }

    #[test]
    fn save_value_creates_the_file_and_folder() {
        let dir = std::env::temp_dir().join(format!("tuxforge-test-{}", std::process::id()));
        let path = dir.join("sub/tuxforge.conf");
        save_value(&path, "theme", "Gruvbox").unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.theme, "Gruvbox");
        // The rest of the template survives.
        assert_eq!(c.restic_units, Config::default().restic_units);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_file_loads_as_defaults() {
        let path = std::env::temp_dir().join("tuxforge-definitely-missing/tuxforge.conf");
        assert_eq!(Config::load(&path).unwrap(), Config::default());
    }
}
