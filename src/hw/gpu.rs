//! Graphics cards, from `/sys/class/drm` plus names from `lspci`.
//!
//! Every GPU the kernel drives appears as `/sys/class/drm/cardN`, whose `device` folder is
//! the PCI device. From there:
//! - **all vendors:** PCI address, vendor, driver (the `driver` symlink);
//! - **amdgpu:** load (`gpu_busy_percent`), VRAM (`mem_info_vram_*`), and temperature,
//!   power and clock from its hwmon folder;
//! - **i915 / xe (Intel):** the current clock when the driver exposes it;
//! - **NVIDIA:** listed with name and driver only. Detailed NVIDIA numbers need NVML, which
//!   is left for after v1 (PLAN.md).
//!
//! Live numbers are skipped for a GPU that is runtime-suspended, since reading them would
//! wake it and cost power. Names come from `lspci`, which runs in a background task.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::sensors::{hwmon_of, pci_short};
use super::{is_suspended, link_name, list_dir, read, read_i64, read_u64};

/// One graphics card's fixed facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gpu {
    /// The PCI device folder in /sys.
    pub device: PathBuf,
    /// Short PCI address, e.g. "05:00.0".
    pub slot: String,
    /// "AMD", "Intel", "NVIDIA" or the raw vendor id.
    pub vendor: String,
    /// The PCI device id (hex), shown when no name is known.
    pub device_id: String,
    /// The kernel driver: "amdgpu", "i915", "nvidia", "nouveau"...
    pub driver: Option<String>,
    /// Whether the firmware used this card for the boot screen (usually the one your
    /// monitors are on).
    pub boot_display: bool,
}

/// One GPU's live numbers. Each is `None` when the driver doesn't report it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuLive {
    /// The GPU is runtime-suspended, so nothing was read.
    pub asleep: bool,
    /// Load from 0.0 to 1.0.
    pub busy: Option<f64>,
    /// VRAM in use and in total, in bytes.
    pub vram: Option<(u64, u64)>,
    /// Temperature in °C.
    pub celsius: Option<f64>,
    /// Power draw in watts.
    pub watts: Option<f64>,
    /// Core clock in MHz.
    pub mhz: Option<u32>,
}

/// Lists every GPU: the one driving the boot display first, then in card order. Cheap: only
/// /sys is read.
pub fn list() -> Vec<Gpu> {
    let mut gpus: Vec<Gpu> = list_dir("/sys/class/drm")
        .into_iter()
        // "card0" is a GPU; "card0-DP-1" is one of its connectors.
        .filter(|n| n.starts_with("card") && !n.contains('-'))
        .filter_map(|card| {
            let device =
                std::fs::canonicalize(Path::new("/sys/class/drm").join(card).join("device"))
                    .ok()?;
            let vendor_id = read(device.join("vendor"))?;
            Some(Gpu {
                slot: pci_short(&device).unwrap_or_default(),
                vendor: vendor_name(&vendor_id),
                device_id: read(device.join("device"))
                    .map(|d| d.trim_start_matches("0x").to_string())
                    .unwrap_or_default(),
                driver: link_name(device.join("driver")),
                boot_display: read(device.join("boot_vga")).as_deref() == Some("1"),
                device,
            })
        })
        .collect();
    // `sort_by_key` is stable, so cards keep their order within each group.
    gpus.sort_by_key(|g| !g.boot_display);
    gpus
}

/// The vendor's name for a PCI vendor id like "0x1002".
fn vendor_name(id: &str) -> String {
    match id {
        "0x1002" => "AMD".into(),
        "0x8086" => "Intel".into(),
        "0x10de" => "NVIDIA".into(),
        "0x1af4" => "Virtio".into(),
        "0x15ad" => "VMware".into(),
        other => other.into(),
    }
}

/// Reads a GPU's live numbers. Nothing is read from a sleeping GPU.
pub fn live(gpu: &Gpu) -> GpuLive {
    let dev = &gpu.device;
    if is_suspended(dev) {
        return GpuLive {
            asleep: true,
            ..GpuLive::default()
        };
    }
    let hwmon = hwmon_of(dev);
    let from_hwmon = |file: &str| hwmon.as_ref().and_then(|h| read_i64(h.join(file)));
    let mut live = GpuLive {
        celsius: from_hwmon("temp1_input").map(|m| m as f64 / 1000.0),
        // amdgpu reports power in microwatts, as an average or an instant reading.
        watts: from_hwmon("power1_average")
            .or_else(|| from_hwmon("power1_input"))
            .map(|uw| uw as f64 / 1_000_000.0),
        // hwmon frequencies are in Hz.
        mhz: from_hwmon("freq1_input").and_then(|hz| u32::try_from(hz / 1_000_000).ok()),
        ..GpuLive::default()
    };
    match gpu.driver.as_deref() {
        Some("amdgpu") => {
            live.busy = read_u64(dev.join("gpu_busy_percent")).map(|p| p as f64 / 100.0);
            live.vram = read_u64(dev.join("mem_info_vram_used"))
                .zip(read_u64(dev.join("mem_info_vram_total")));
        }
        Some("i915") | Some("xe") => {
            // Intel puts the current GPU clock on the card folder, not the PCI device.
            live.mhz = live.mhz.or_else(|| intel_mhz(dev));
        }
        _ => {}
    }
    live
}

/// An Intel GPU's current clock: `gt_cur_freq_mhz` in its drm card folder.
fn intel_mhz(device: &Path) -> Option<u32> {
    let card = list_dir(device.join("drm"))
        .into_iter()
        .find(|n| n.starts_with("card"))?;
    read_u64(device.join("drm").join(card).join("gt_cur_freq_mhz"))
        .and_then(|m| u32::try_from(m).ok())
}

/// A GPU's marketing name and the company that built the card, from `lspci`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuName {
    /// The chip's name, e.g. "Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M".
    pub name: String,
    /// The card maker, e.g. "XFX Limited", when it differs from the chip vendor.
    pub maker: Option<String>,
}

/// Runs `lspci -mm` and returns the names of display devices by short PCI address. Run in
/// a background task; `None` if lspci isn't installed or fails.
pub fn names() -> Option<HashMap<String, GpuName>> {
    let out = std::process::Command::new("lspci")
        .arg("-mm")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse_lspci(&String::from_utf8_lossy(&out.stdout)))
}

/// Parses `lspci -mm` lines: `slot "class" "vendor" "device" -rXX -pXX "subvendor" "subdevice"`.
/// Only display controllers (VGA, 3D, Display) are kept.
fn parse_lspci(text: &str) -> HashMap<String, GpuName> {
    let mut names = HashMap::new();
    for line in text.lines() {
        let fields = split_quoted(line);
        // fields: slot, class, vendor, device, subvendor, subdevice (options dropped).
        let [slot, class, vendor, device, rest @ ..] = fields.as_slice() else {
            continue;
        };
        if !["VGA", "3D", "Display"].iter().any(|c| class.contains(c)) {
            continue;
        }
        let maker = rest
            .first()
            .filter(|m| !m.is_empty() && *m != vendor)
            .cloned();
        names.insert(
            slot.clone(),
            GpuName {
                name: bracketed(device).unwrap_or(device).to_string(),
                maker,
            },
        );
    }
    names
}

/// The text inside the last `[...]` of `s`, e.g. the marketing name in
/// "Navi 31 [Radeon RX 7900 XTX]".
fn bracketed(s: &str) -> Option<&str> {
    let start = s.rfind('[')?;
    let end = s[start..].find(']')? + start;
    Some(&s[start + 1..end]).filter(|t| !t.is_empty())
}

/// Splits an `lspci -mm` line into fields: quoted strings, and bare words except `-r`/`-p`
/// style options.
fn split_quoted(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let field: String = chars.by_ref().take_while(|&c| c != '"').collect();
            fields.push(field);
        } else {
            let word: String =
                std::iter::from_fn(|| chars.next_if(|c| !c.is_whitespace())).collect();
            if !word.starts_with('-') {
                fields.push(word);
            }
        }
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    const LSPCI: &str = r#"00:00.0 "Host bridge" "Advanced Micro Devices, Inc. [AMD]" "Root Complex" "ASUSTeK" "Device 8877"
05:00.0 "VGA compatible controller" "Advanced Micro Devices, Inc. [AMD/ATI]" "Navi 31 [Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M]" -rc8 -p00 "XFX Limited" "RX-79XMERCB9 [SPEEDSTER MERC 310 RX 7900 XTX]"
7d:00.0 "VGA compatible controller" "Advanced Micro Devices, Inc. [AMD/ATI]" "Granite Ridge [Radeon 610M]" -rc1 -p00 "ASUSTeK Computer Inc." "Device 8877"
01:00.0 "3D controller" "NVIDIA Corporation" "GA107M" -ra1 "NVIDIA Corporation" "Device 1234"
"#;

    #[test]
    fn lspci_names_keep_only_display_devices() {
        let names = parse_lspci(LSPCI);
        assert_eq!(names.len(), 3);
        let xtx = &names["05:00.0"];
        assert_eq!(xtx.name, "Radeon RX 7900 XT/7900 XTX/7900 GRE/7900M");
        assert_eq!(xtx.maker.as_deref(), Some("XFX Limited"));
        assert_eq!(names["7d:00.0"].name, "Radeon 610M");
        // No brackets: the whole device name; same maker as vendor: no maker.
        assert_eq!(names["01:00.0"].name, "GA107M");
        assert_eq!(names["01:00.0"].maker, None);
    }

    #[test]
    fn quoted_fields_and_options() {
        assert_eq!(
            split_quoted(r#"05:00.0 "a b" -rc8 "c""#),
            ["05:00.0", "a b", "c"]
        );
    }

    #[test]
    fn vendors() {
        assert_eq!(vendor_name("0x1002"), "AMD");
        assert_eq!(vendor_name("0x10de"), "NVIDIA");
        assert_eq!(vendor_name("0xabcd"), "0xabcd");
    }

    #[test]
    fn listing_this_machine_never_panics() {
        for gpu in list() {
            let _ = live(&gpu);
        }
    }
}
