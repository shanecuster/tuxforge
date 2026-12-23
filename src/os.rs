//! The operating system's identity, from `/etc/os-release`.
//!
//! `os-release` is a list of `KEY=value` lines that every current Linux distro ships, for
//! example `PRETTY_NAME="CachyOS"`, `ID=cachyos`, `ID_LIKE=arch`. Values may be quoted with
//! `"` or `'`. See `man os-release`.

use std::path::Path;

/// The parts of `os-release` tuxforge uses. Missing keys are empty strings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OsRelease {
    /// The human-readable name, e.g. "CachyOS" (falls back to `NAME`, then "Linux").
    pub pretty_name: String,
    /// The distro's short id, e.g. "cachyos".
    pub id: String,
    /// The distros this one is based on, e.g. ["arch"].
    pub id_like: Vec<String>,
    /// The distro's logo name, e.g. "cachyos" (a hint for picking the ASCII logo).
    pub logo: String,
}

impl OsRelease {
    /// Reads `/etc/os-release`, or `/usr/lib/os-release` if the first is missing (the spec
    /// allows either). If neither can be read, everything is empty and the name is "Linux".
    pub fn load() -> OsRelease {
        ["/etc/os-release", "/usr/lib/os-release"]
            .iter()
            .find_map(|p| std::fs::read_to_string(Path::new(p)).ok())
            .map(|text| OsRelease::parse(&text))
            .unwrap_or_else(|| OsRelease::parse(""))
    }

    /// Parses the text of an `os-release` file.
    pub fn parse(text: &str) -> OsRelease {
        let mut os = OsRelease::default();
        let mut name = String::new();
        for line in text.lines().map(str::trim) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            // Strip one pair of matching quotes, if there are any.
            let value = value.trim();
            let value = ['"', '\'']
                .iter()
                .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
                .unwrap_or(value)
                .to_string();
            match key.trim() {
                "PRETTY_NAME" => os.pretty_name = value,
                "NAME" => name = value,
                "ID" => os.id = value.to_lowercase(),
                "ID_LIKE" => {
                    os.id_like = value.split_whitespace().map(str::to_lowercase).collect();
                }
                "LOGO" => os.logo = value.to_lowercase(),
                _ => {}
            }
        }
        // Fall back to NAME, then to plain "Linux", so there is always something to show.
        if os.pretty_name.is_empty() {
            os.pretty_name = if name.is_empty() {
                "Linux".into()
            } else {
                name
            };
        }
        os
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cachyos() {
        let os = OsRelease::parse(
            "NAME=\"CachyOS Linux\"\nPRETTY_NAME=\"CachyOS\"\nID=cachyos\nID_LIKE=arch\n\
             ANSI_COLOR=\"38;2;23;147;209\"\nLOGO=cachyos\n",
        );
        assert_eq!(os.pretty_name, "CachyOS");
        assert_eq!(os.id, "cachyos");
        assert_eq!(os.id_like, ["arch"]);
        assert_eq!(os.logo, "cachyos");
    }

    #[test]
    fn single_quotes_and_several_id_like_values() {
        let os = OsRelease::parse("ID='linuxmint'\nID_LIKE='ubuntu debian'\n");
        assert_eq!(os.id, "linuxmint");
        assert_eq!(os.id_like, ["ubuntu", "debian"]);
    }

    #[test]
    fn names_fall_back_to_name_then_linux() {
        assert_eq!(OsRelease::parse("NAME=Foo\n").pretty_name, "Foo");
        assert_eq!(OsRelease::parse("").pretty_name, "Linux");
    }
}
