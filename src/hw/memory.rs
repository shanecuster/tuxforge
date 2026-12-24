//! RAM: usage from `/proc/meminfo`, and speed and slots from a cached `dmidecode` report.
//!
//! The memory modules' speed, size per slot, maker and serial number live in the
//! firmware's DMI tables, which only root can read. tuxforge never runs `sudo`, so instead
//! you create a cache file once (PLAN.md, step 1 decisions):
//! ```text
//! mkdir -p ~/.cache/tuxforge && sudo dmidecode -t memory > ~/.cache/tuxforge/memory.txt
//! ```
//! and the panel reads it. When it's missing, the panel shows that command.

use std::path::{Path, PathBuf};

/// The command that creates the cache file, shown when it's missing.
pub const CACHE_COMMAND: &str =
    "mkdir -p ~/.cache/tuxforge && sudo dmidecode -t memory > ~/.cache/tuxforge/memory.txt";

/// Where the cache file lives.
pub fn cache_path() -> PathBuf {
    crate::config::cache_dir().join("memory.txt")
}

/// RAM and swap use, in bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Installed RAM the kernel can use.
    pub total: u64,
    /// RAM that programs could still get without swapping (`MemAvailable`).
    pub available: u64,
    /// Swap size (including zram).
    pub swap_total: u64,
    /// Swap free.
    pub swap_free: u64,
}

/// Reads `/proc/meminfo`.
pub fn usage() -> Option<Usage> {
    Some(parse_meminfo(
        &std::fs::read_to_string("/proc/meminfo").ok()?,
    ))
}

/// Parses `/proc/meminfo` lines like `MemTotal:       129456789 kB`.
fn parse_meminfo(text: &str) -> Usage {
    let mut usage = Usage::default();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        // Values are in kibibytes.
        let Some(kib) = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok())
        else {
            continue;
        };
        let bytes = kib * 1024;
        match key {
            "MemTotal" => usage.total = bytes,
            "MemAvailable" => usage.available = bytes,
            "SwapTotal" => usage.swap_total = bytes,
            "SwapFree" => usage.swap_free = bytes,
            _ => {}
        }
    }
    usage
}

/// One memory slot from the dmidecode report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Module {
    /// The slot's name on the board, e.g. "DIMM_A2".
    pub locator: String,
    /// The module's size, e.g. "32 GB"; `None` for an empty slot.
    pub size: Option<String>,
    /// "DDR5", "DDR4"...
    pub kind: Option<String>,
    /// The speed it is running at ("Configured Memory Speed"), else its rated speed.
    pub speed: Option<String>,
    /// The maker.
    pub maker: Option<String>,
    /// The part number.
    pub part: Option<String>,
    /// The serial number (hidden in screenshot mode).
    pub serial: Option<String>,
}

/// Reads and parses the cache file. `None` when it doesn't exist (or isn't a dmidecode
/// memory report).
pub fn modules(path: &Path) -> Option<Vec<Module>> {
    let text = std::fs::read_to_string(path).ok()?;
    let modules = parse_dmidecode(&text);
    (!modules.is_empty()).then_some(modules)
}

/// Parses `dmidecode -t memory`: each "Memory Device" section becomes a [`Module`].
pub fn parse_dmidecode(text: &str) -> Vec<Module> {
    let mut modules = Vec::new();
    let mut current: Option<Module> = None;
    for line in text.lines() {
        // Sections start with an unindented title line.
        if !line.starts_with(['\t', ' ']) {
            if let Some(m) = current.take() {
                modules.push(m);
            }
            if line.trim() == "Memory Device" {
                current = Some(Module::default());
            }
            continue;
        }
        let Some(module) = current.as_mut() else {
            continue;
        };
        let Some((key, value)) = line.trim().split_once(':') else {
            continue;
        };
        let value = value.trim();
        // dmidecode's ways of saying "nothing here".
        let empty = matches!(
            value,
            "" | "Unknown" | "Not Specified" | "None" | "No Module Installed"
        );
        let known = (!empty).then(|| value.to_string());
        match key.trim() {
            "Locator" => module.locator = value.to_string(),
            "Size" => module.size = known.clone(),
            "Type" => module.kind = known.clone(),
            "Configured Memory Speed" => module.speed = known.clone().or(module.speed.take()),
            "Speed" if module.speed.is_none() => module.speed = known.clone(),
            "Manufacturer" => module.maker = known.clone(),
            "Part Number" => module.part = known.clone(),
            "Serial Number" => module.serial = known.clone(),
            _ => {}
        }
    }
    if let Some(m) = current {
        modules.push(m);
    }
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    const DMI: &str = "\
# dmidecode 3.7
Handle 0x0010, DMI type 16, 23 bytes
Physical Memory Array
\tNumber Of Devices: 2

Handle 0x0011, DMI type 17, 92 bytes
Memory Device
\tSize: 32 GB
\tLocator: DIMM_A2
\tType: DDR5
\tSpeed: 6400 MT/s
\tManufacturer: Kingston
\tSerial Number: 1A2B3C4D
\tPart Number: KF564C32-32
\tConfigured Memory Speed: 6000 MT/s

Handle 0x0012, DMI type 17, 92 bytes
Memory Device
\tSize: No Module Installed
\tLocator: DIMM_A1
\tType: Unknown
\tSpeed: Unknown
\tManufacturer: Unknown
";

    #[test]
    fn modules_and_empty_slots() {
        let m = parse_dmidecode(DMI);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].locator, "DIMM_A2");
        assert_eq!(m[0].size.as_deref(), Some("32 GB"));
        assert_eq!(m[0].kind.as_deref(), Some("DDR5"));
        // The configured (running) speed wins over the rated one.
        assert_eq!(m[0].speed.as_deref(), Some("6000 MT/s"));
        assert_eq!(m[0].part.as_deref(), Some("KF564C32-32"));
        assert_eq!(m[0].serial.as_deref(), Some("1A2B3C4D"));
        assert_eq!(m[1].size, None);
        assert_eq!(m[1].maker, None);
    }

    #[test]
    fn meminfo_in_bytes() {
        let u = parse_meminfo(
            "MemTotal:  1000 kB\nMemFree: 10 kB\nMemAvailable:  600 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
        );
        assert_eq!(u.total, 1_024_000);
        assert_eq!(u.available, 614_400);
        assert_eq!(u.swap_total, 0);
    }

    #[test]
    fn a_missing_cache_is_none() {
        assert_eq!(modules(Path::new("/definitely/missing/memory.txt")), None);
    }
}
