//! Readers for the Hardware view. Each module turns kernel files (and, where root would
//! otherwise be needed, a D-Bus service) into plain data; the panels in
//! [`crate::panels::hardware`] draw it.
//!
//! Everything here reads `/sys` or `/proc`, which the kernel answers from memory, so it's
//! cheap and can't hang. The two exceptions run in background tasks: UDisks2 over D-Bus
//! ([`drives::health`]) and `lspci` for GPU names ([`gpu::names`]).

pub mod drives;
pub mod gpu;
pub mod memory;
pub mod network;
pub mod sensors;

use std::path::Path;

/// A sysfs or procfs file's contents with surrounding whitespace removed, or `None` if it
/// can't be read or is empty.
pub fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// A file holding one whole number, like `/sys/class/hwmon/hwmon0/temp1_input`.
pub fn read_i64(path: impl AsRef<Path>) -> Option<i64> {
    read(path)?.parse().ok()
}

/// A file holding one unsigned number, like a byte counter.
pub fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read(path)?.parse().ok()
}

/// The last part of the path a symlink points to, e.g. a device's `driver` link gives
/// "amdgpu".
pub fn link_name(path: impl AsRef<Path>) -> Option<String> {
    let target = std::fs::read_link(path).ok()?;
    Some(target.file_name()?.to_string_lossy().into_owned())
}

/// The entries of a directory, sorted by name so the screen order never shuffles.
pub fn list_dir(path: impl AsRef<Path>) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort_by(|a, b| natural_cmp(a, b));
    names
}

/// Compares names so that numbers sort by value: "hwmon2" before "hwmon10", "cpu9" before
/// "cpu10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    // Split each name into its text before the trailing number, and the number.
    let split = |s: &str| {
        let digits = s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (text, number) = s.split_at(s.len() - digits);
        (text.to_string(), number.parse::<u64>().ok())
    };
    split(a).cmp(&split(b))
}

/// Whether a PCI device is runtime-suspended (powered down to save energy). Reading most of
/// a sleeping GPU's files would wake it up, so the GPU panel checks this first.
pub fn is_suspended(device: impl AsRef<Path>) -> bool {
    read(device.as_ref().join("power/runtime_status")).as_deref() == Some("suspended")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_sorts_numbers_by_value() {
        let mut names = vec!["hwmon10", "hwmon2", "hwmon1", "card1", "card0"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["card0", "card1", "hwmon1", "hwmon2", "hwmon10"]);
    }

    #[test]
    fn readers_return_none_for_missing_files() {
        assert_eq!(read("/definitely/missing"), None);
        assert_eq!(read_i64("/definitely/missing"), None);
        assert!(list_dir("/definitely/missing").is_empty());
    }

    #[test]
    fn proc_files_read_and_parse() {
        assert!(read("/proc/sys/kernel/osrelease").is_some());
        assert!(read_u64("/proc/sys/kernel/pid_max").is_some());
    }
}
