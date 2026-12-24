//! Installed Flatpaks, from `flatpak list`.
//!
//! `flatpak list --app --columns=...` prints one tab-separated line per app; runtimes (the
//! shared platforms apps run on) are only counted. Without the `flatpak` command, the
//! card says "not available".

use std::process::Command;

/// One installed Flatpak app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// The app ID, e.g. "org.mozilla.firefox".
    pub id: String,
    /// Its display name, e.g. "Firefox".
    pub name: String,
    /// The version the app reports (may be empty).
    pub version: String,
    /// The remote it came from, e.g. "flathub".
    pub origin: String,
    /// "system" or "user".
    pub installation: String,
    /// Installed size in bytes (0 when flatpak didn't say).
    pub size: u64,
}

/// The apps (in display-name order) and how many runtimes are installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flatpaks {
    /// Installed apps.
    pub apps: Vec<App>,
    /// How many runtimes are installed.
    pub runtimes: usize,
}

/// Runs `flatpak list` twice (apps, then runtimes). `None` when flatpak isn't installed.
pub fn installed() -> Option<Flatpaks> {
    let apps = run(&[
        "list",
        "--app",
        "--columns=application,name,version,origin,installation,size",
    ])?;
    let runtimes = run(&["list", "--runtime", "--columns=application"])
        .map(|text| text.lines().filter(|l| !l.trim().is_empty()).count())
        .unwrap_or(0);
    let mut apps = parse_apps(&apps);
    apps.sort_by_key(|a| a.name.to_lowercase());
    Some(Flatpaks { apps, runtimes })
}

/// Runs `flatpak` with `args` and returns its output, or `None` if it fails.
fn run(args: &[&str]) -> Option<String> {
    let out = Command::new("flatpak").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Parses the tab-separated app lines.
fn parse_apps(text: &str) -> Vec<App> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t').map(str::trim);
            let id = f.next().filter(|s| !s.is_empty())?.to_string();
            let name = f
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .to_string();
            Some(App {
                name,
                version: f.next().unwrap_or("").to_string(),
                origin: f.next().unwrap_or("").to_string(),
                installation: f.next().unwrap_or("").to_string(),
                size: f.next().and_then(parse_size).unwrap_or(0),
                id,
            })
        })
        .collect()
}

/// Parses flatpak's sizes, like "556.8 MB" or "2.3 GB" (decimal units, and a non-breaking
/// space between number and unit), into bytes.
fn parse_size(text: &str) -> Option<u64> {
    let text = text.replace('\u{a0}', " ");
    let (number, unit) = text.trim().split_once(' ').unwrap_or((text.trim(), "B"));
    let number: f64 = number.parse().ok()?;
    let scale = match unit.trim() {
        "B" | "bytes" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((number * scale) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_parsed_with_sizes() {
        let apps = parse_apps(
            "org.gimp.GIMP\tGNU Image Manipulation Program\t3.0.4\tflathub\tsystem\t1.2\u{a0}GB\n\
             com.example.NoName\t\t\tflathub\tuser\t\n",
        );
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "GNU Image Manipulation Program");
        assert_eq!(apps[0].size, 1_200_000_000);
        assert_eq!(apps[0].installation, "system");
        // No display name: the ID stands in.
        assert_eq!(apps[1].name, "com.example.NoName");
        assert_eq!(apps[1].size, 0);
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1.6\u{a0}MB"), Some(1_600_000));
        assert_eq!(parse_size("512 kB"), Some(512_000));
        assert_eq!(parse_size("junk"), None);
    }
}
