//! AppImages: single-file apps with no central registry, so they're found by looking.
//!
//! Looked for in:
//! - the usual folders: `~/Applications`, `~/AppImages`, `~/.local/bin`, `~/bin`,
//!   `~/Downloads`, `~/Desktop` (and one level of subfolders in `~/Applications` and
//!   `/opt`);
//! - `.desktop` launchers in `~/.local/share/applications`, whose `Exec=` line names an
//!   AppImage anywhere.
//!
//! A file counts when its name ends in `.AppImage` (any case), or when it is an executable
//! whose header carries the AppImage mark (bytes 8-10 are "AI" and a type of 1 or 2), which
//! catches AppImages renamed to plain commands. Only the first 11 bytes are ever read.
//! Some AppImages will still be missed; PLAN.md says so.

use std::collections::HashSet;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// One AppImage found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppImage {
    /// A readable name from the file name, e.g. "Sengi" from "Sengi-1.8.0-linux.AppImage".
    pub name: String,
    /// The version from the file name, when it has one.
    pub version: Option<String>,
    /// Where it is.
    pub path: PathBuf,
    /// File size in bytes.
    pub size: u64,
}

/// Every AppImage found, in name order, each listed once.
pub fn find_all() -> Vec<AppImage> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    // (folder, how many levels of subfolders to look in)
    let folders = [
        (home.join("Applications"), 1),
        (home.join("AppImages"), 1),
        (home.join(".local/bin"), 0),
        (home.join("bin"), 0),
        (home.join("Downloads"), 0),
        (home.join("Desktop"), 0),
        (PathBuf::from("/opt"), 1),
    ];
    let mut paths = Vec::new();
    for (folder, depth) in &folders {
        scan(folder, *depth, &mut paths);
    }
    paths.extend(from_launchers(&home.join(".local/share/applications")));

    // The same file can be found twice (a launcher and its folder, or a symlink).
    let mut seen = HashSet::new();
    let mut list: Vec<AppImage> = paths
        .into_iter()
        .filter(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())))
        .filter_map(|path| {
            let size = std::fs::metadata(&path).ok()?.len();
            let file = path.file_name()?.to_string_lossy().into_owned();
            let (name, version) = split_name(&file);
            Some(AppImage {
                name,
                version,
                path,
                size,
            })
        })
        .collect();
    list.sort_by_key(|a| a.name.to_lowercase());
    list
}

/// Adds the AppImages in `folder` to `out`, looking `depth` levels of subfolders deep.
fn scan(folder: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // `metadata` follows symlinks, so a link in ~/.local/bin to an AppImage counts.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth > 0 {
                scan(&path, depth - 1, out);
            }
        } else if meta.is_file() && is_appimage(&path, meta.permissions().mode()) {
            out.push(path);
        }
    }
}

/// Whether the file at `path` (with Unix `mode`) is an AppImage: by name, or by the mark in
/// an executable's header.
fn is_appimage(path: &Path, mode: u32) -> bool {
    if has_appimage_extension(path) {
        return true;
    }
    if mode & 0o111 == 0 {
        return false;
    }
    let mut header = [0u8; 11];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok_and(|()| has_appimage_mark(&header))
}

/// Whether the name ends in ".AppImage", ignoring case.
fn has_appimage_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
}

/// Whether an ELF header carries the AppImage mark: "AI" then 1 or 2 at bytes 8-10.
fn has_appimage_mark(header: &[u8; 11]) -> bool {
    header.starts_with(b"\x7fELF") && &header[8..10] == b"AI" && matches!(header[10], 1 | 2)
}

/// AppImages named by `.desktop` launchers in `folder`: the program in each `Exec=` line,
/// when it is an existing `.AppImage` file.
fn from_launchers(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "desktop"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| exec_program(&text))
        .filter(|p| has_appimage_extension(p) && p.is_file())
        .collect()
}

/// The program an `Exec=` line runs: its first word, with quotes removed.
fn exec_program(desktop: &str) -> Option<PathBuf> {
    let exec = desktop
        .lines()
        .find_map(|l| l.trim().strip_prefix("Exec="))?
        .trim();
    let program = if let Some(quoted) = exec.strip_prefix('"') {
        quoted.split('"').next()?
    } else {
        exec.split_whitespace().next()?
    };
    Some(PathBuf::from(program))
}

/// Splits a file name like "Sengi-1.8.0-linux.AppImage" into a name ("Sengi") and a
/// version ("1.8.0"). The version is the first part that starts with a digit (or "v" and a
/// digit); system tags like "x86_64" or "linux" are dropped from both.
fn split_name(file: &str) -> (String, Option<String>) {
    let stem = if has_appimage_extension(Path::new(file)) {
        &file[..file.len() - ".appimage".len()]
    } else {
        file
    };
    const TAGS: &[&str] = &[
        "x86_64", "x86-64", "amd64", "aarch64", "arm64", "linux", "linux64", "x64",
    ];
    let parts: Vec<&str> = stem
        .split(['-', '_'])
        .filter(|p| !p.is_empty() && !TAGS.iter().any(|t| p.eq_ignore_ascii_case(t)))
        .collect();
    let is_version = |p: &str| {
        let p = p.strip_prefix(['v', 'V']).unwrap_or(p);
        p.starts_with(|c: char| c.is_ascii_digit())
    };
    match parts.iter().position(|p| is_version(p)) {
        // A version as the very first part would leave no name, so keep it as the name.
        Some(at) if at > 0 => (parts[..at].join("-"), Some(parts[at].to_string())),
        _ => (parts.join("-"), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_versions_from_file_names() {
        assert_eq!(
            split_name("Sengi-1.8.0-linux.AppImage"),
            ("Sengi".into(), Some("1.8.0".into()))
        );
        assert_eq!(split_name("polygpt.AppImage"), ("polygpt".into(), None));
        assert_eq!(
            split_name("Obsidian-v1.7.7_x86_64.appimage"),
            ("Obsidian".into(), Some("v1.7.7".into()))
        );
        assert_eq!(
            split_name("my-cool-app-2.0-x86_64.AppImage"),
            ("my-cool-app".into(), Some("2.0".into()))
        );
    }

    #[test]
    fn the_header_mark() {
        let mut header = *b"\x7fELF\x02\x01\x01\x00AI\x02";
        assert!(has_appimage_mark(&header));
        header[10] = 3;
        assert!(!has_appimage_mark(&header));
        assert!(!has_appimage_mark(b"#!/bin/sAI\x02"));
    }

    #[test]
    fn exec_lines() {
        assert_eq!(
            exec_program("[Desktop Entry]\nName=X\nExec=\"/a b/X.AppImage\" %U\n"),
            Some(PathBuf::from("/a b/X.AppImage"))
        );
        assert_eq!(
            exec_program("Exec=/opt/x/X.AppImage --flag"),
            Some(PathBuf::from("/opt/x/X.AppImage"))
        );
        assert_eq!(exec_program("Name=nothing"), None);
    }

    #[test]
    fn scanning_finds_marked_and_named_files_once() {
        let dir = std::env::temp_dir().join(format!("tuxforge-appimage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // One by name, one by header mark (executable), one plain script.
        std::fs::write(dir.join("Tool-1.0.AppImage"), b"x").unwrap();
        std::fs::write(
            dir.join("sub/renamed"),
            b"\x7fELF\x02\x01\x01\x00AI\x02rest",
        )
        .unwrap();
        std::fs::write(dir.join("script"), b"#!/bin/sh\n").unwrap();
        for f in ["sub/renamed", "script"] {
            std::fs::set_permissions(dir.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut found = Vec::new();
        scan(&dir, 0, &mut found);
        assert_eq!(found, vec![dir.join("Tool-1.0.AppImage")]);
        found.clear();
        scan(&dir, 1, &mut found);
        found.sort();
        assert_eq!(
            found,
            vec![dir.join("Tool-1.0.AppImage"), dir.join("sub/renamed")]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
