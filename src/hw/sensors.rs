//! Temperature and fan sensors from `/sys/class/hwmon`.
//!
//! Each `hwmonN` folder is one sensor chip with a `name` ("k10temp", "nvme", "amdgpu") and
//! files like `temp1_input` (millidegrees Celsius), `temp1_label` ("Tctl"), `temp1_crit`
//! and `fan1_input` (RPM). Chips get a friendlier name where the chip name is known, and
//! readings that can't be real (an unplugged probe reads −63 °C) are dropped.

use std::path::{Path, PathBuf};

use super::{is_suspended, list_dir, read, read_i64};

/// One sensor chip and its readings.
#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    /// A friendly name: "CPU", "GPU 05:00.0", "NVMe WD_BLACK SN850X 4000GB", "RAM module 1".
    pub name: String,
    /// Temperatures, in reading order.
    pub temps: Vec<Temp>,
    /// Fan speeds in RPM (only fans that report one).
    pub fans: Vec<u32>,
    /// The chip belongs to a device that's asleep, so it wasn't read (reading would wake it).
    pub asleep: bool,
}

/// One temperature reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Temp {
    /// The sensor's label ("Tctl", "edge", "Composite"), or "temp" when it has none.
    pub label: String,
    /// Degrees Celsius.
    pub celsius: f64,
    /// The chip's own "too hot" point, if it reports one (`temp*_crit`, else `temp*_max`).
    pub limit: Option<f64>,
}

/// Readings outside this range are taken to be missing probes, not temperatures.
const PLAUSIBLE: std::ops::RangeInclusive<f64> = -30.0..=150.0;

/// The folder holding every sensor chip.
const HWMON: &str = "/sys/class/hwmon";

/// Reads every sensor chip. Cheap: a few dozen small kernel files.
pub fn read_all() -> Vec<Chip> {
    // Number spd5118 (RAM) chips in order, so modules read "RAM module 1, 2...".
    let mut ram_modules = 0;
    list_dir(HWMON)
        .into_iter()
        .filter_map(|entry| {
            let dir = Path::new(HWMON).join(&entry);
            let raw = read(dir.join("name"))?;
            if raw == "spd5118" || raw == "jc42" {
                ram_modules += 1;
            }
            read_chip(&dir, &raw, ram_modules)
        })
        .collect()
}

/// Reads one chip folder. `None` for a chip with nothing worth showing.
fn read_chip(dir: &Path, raw: &str, ram_module: usize) -> Option<Chip> {
    let device = std::fs::canonicalize(dir.join("device")).ok();
    let name = friendly_name(raw, device.as_deref(), ram_module);

    // A sleeping GPU's sensors would wake it; report it as asleep instead.
    if let Some(dev) = &device
        && raw == "amdgpu"
        && is_suspended(dev)
    {
        return Some(Chip {
            name,
            temps: Vec::new(),
            fans: Vec::new(),
            asleep: true,
        });
    }

    let files = list_dir(dir);
    let temps: Vec<Temp> = files
        .iter()
        .filter_map(|f| f.strip_suffix("_input").filter(|s| s.starts_with("temp")))
        .filter_map(|base| {
            let celsius = read_i64(dir.join(format!("{base}_input")))? as f64 / 1000.0;
            if !PLAUSIBLE.contains(&celsius) {
                return None;
            }
            let limit = ["crit", "max"]
                .iter()
                .filter_map(|kind| read_i64(dir.join(format!("{base}_{kind}"))))
                .map(|m| m as f64 / 1000.0)
                .find(|l| *l > 0.0 && *l < 200.0);
            Some(Temp {
                label: read(dir.join(format!("{base}_label"))).unwrap_or_else(|| "temp".into()),
                celsius,
                limit,
            })
        })
        .collect();
    let fans: Vec<u32> = files
        .iter()
        .filter(|f| f.starts_with("fan") && f.ends_with("_input"))
        .filter_map(|f| read_i64(dir.join(f)))
        .filter_map(|rpm| u32::try_from(rpm).ok())
        .filter(|rpm| *rpm > 0)
        .collect();
    if temps.is_empty() && fans.is_empty() {
        return None;
    }
    Some(Chip {
        name,
        temps,
        fans,
        asleep: false,
    })
}

/// A readable name for a chip, from its driver name and the device it belongs to.
fn friendly_name(raw: &str, device: Option<&Path>, ram_module: usize) -> String {
    match raw {
        "k10temp" | "coretemp" | "zenpower" => "CPU".into(),
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe" => match device.and_then(pci_short) {
            Some(slot) => format!("GPU {slot}"),
            None => "GPU".into(),
        },
        "nvme" => {
            // The hwmon's device is the NVMe controller, whose folder has the model.
            let model = device.and_then(|d| read(d.join("model")));
            model.map_or_else(|| "NVMe".into(), |m| format!("NVMe {m}"))
        }
        "spd5118" | "jc42" => format!("RAM module {ram_module}"),
        "asusec" | "nct6775" | "nct6798" | "it87" | "asus" => "Motherboard".into(),
        "acpitz" => "ACPI".into(),
        "iwlwifi" | "iwlwifi_1" | "mt7921_phy0" | "mt7925_phy0" | "mt7925_phy1" => "Wi-Fi".into(),
        name if name.contains("phy") || name.contains("wifi") => "Wi-Fi".into(),
        name if name.contains("xhci") => "USB controller".into(),
        // Network cards name their hwmon after the interface ("enp15s0").
        name if Path::new("/sys/class/net").join(name).exists() => format!("Network {name}"),
        other => other.into(),
    }
}

/// The short PCI address of a device folder, e.g. "05:00.0" from ".../0000:05:00.0".
pub fn pci_short(device: &Path) -> Option<String> {
    let name = device.file_name()?.to_string_lossy().into_owned();
    // "0000:05:00.0" -> drop the "0000:" domain when it's the usual zero.
    Some(name.strip_prefix("0000:").unwrap_or(&name).to_string())
}

/// The hwmon folder of a device (e.g. a GPU), if it has one.
pub fn hwmon_of(device: &Path) -> Option<PathBuf> {
    let first = list_dir(device.join("hwmon")).into_iter().next()?;
    Some(device.join("hwmon").join(first))
}

/// The file holding the CPU package temperature: k10temp's "Tctl" (AMD), coretemp's
/// "Package id 0" (Intel), else the CPU chip's first sensor. Found once, then read each
/// tick without scanning every chip again.
pub fn cpu_temp_input() -> Option<PathBuf> {
    for entry in list_dir(HWMON) {
        let dir = Path::new(HWMON).join(&entry);
        let name = read(dir.join("name")).unwrap_or_default();
        if !["k10temp", "coretemp", "zenpower"].contains(&name.as_str()) {
            continue;
        }
        let inputs: Vec<String> = list_dir(&dir)
            .into_iter()
            .filter(|f| f.starts_with("temp") && f.ends_with("_input"))
            .collect();
        let labelled = inputs.iter().find(|f| {
            let label = read(dir.join(f.replace("_input", "_label"))).unwrap_or_default();
            label == "Tctl" || label == "Tdie" || label.starts_with("Package")
        });
        if let Some(file) = labelled.or(inputs.first()) {
            return Some(dir.join(file));
        }
    }
    None
}

/// The temperature files of the RAM modules' sensors (spd5118 for DDR5, jc42 for DDR4),
/// in module order.
pub fn ram_temp_inputs() -> Vec<PathBuf> {
    list_dir(HWMON)
        .into_iter()
        .map(|entry| Path::new(HWMON).join(entry))
        .filter(|dir| matches!(read(dir.join("name")).as_deref(), Some("spd5118" | "jc42")))
        .map(|dir| dir.join("temp1_input"))
        .filter(|file| file.exists())
        .collect()
}

/// The CPU package temperature, if a CPU sensor is found: k10temp's "Tctl" (AMD) or
/// coretemp's "Package id 0" (Intel), else the CPU chip's first reading.
pub fn cpu_temperature(chips: &[Chip]) -> Option<f64> {
    let cpu = chips.iter().find(|c| c.name == "CPU")?;
    cpu.temps
        .iter()
        .find(|t| t.label == "Tctl" || t.label.starts_with("Package"))
        .or_else(|| cpu.temps.first())
        .map(|t| t.celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_chips_get_friendly_names() {
        assert_eq!(friendly_name("k10temp", None, 0), "CPU");
        assert_eq!(friendly_name("spd5118", None, 2), "RAM module 2");
        assert_eq!(friendly_name("asusec", None, 0), "Motherboard");
        assert_eq!(
            friendly_name(
                "amdgpu",
                Some(Path::new("/sys/devices/pci0000:00/0000:05:00.0")),
                0
            ),
            "GPU 05:00.0"
        );
        assert_eq!(friendly_name("prom21_xhci", None, 0), "USB controller");
        assert_eq!(friendly_name("mystery", None, 0), "mystery");
    }

    #[test]
    fn cpu_temperature_prefers_tctl() {
        let t = |label: &str, celsius: f64| Temp {
            label: label.into(),
            celsius,
            limit: None,
        };
        let chips = vec![Chip {
            name: "CPU".into(),
            temps: vec![t("Tccd1", 36.5), t("Tctl", 50.0)],
            fans: vec![],
            asleep: false,
        }];
        assert_eq!(cpu_temperature(&chips), Some(50.0));
        assert_eq!(cpu_temperature(&[]), None);
    }

    #[test]
    fn reading_this_machine_never_panics_and_drops_impossible_values() {
        for chip in read_all() {
            for t in chip.temps {
                assert!(
                    PLAUSIBLE.contains(&t.celsius),
                    "{}: {}",
                    chip.name,
                    t.celsius
                );
            }
        }
    }
}
