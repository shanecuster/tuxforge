//! Physical drives from `/sys/block`, and their health from UDisks2.
//!
//! `/sys/block/<name>` lists every whole disk with its size, model, whether it's removable
//! and whether it spins. Health (temperature, hours powered on, warnings) needs the drive's
//! SMART data, which only root can read directly; UDisks2, the desktop's disk service,
//! shares it with normal users over D-Bus. tuxforge asks it with one `busctl` call, which
//! runs in a background task (a D-Bus service that doesn't answer must not freeze the
//! screen). Without `busctl` or UDisks2, health simply says "not available".

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use super::{list_dir, read, read_u64};

/// One whole disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    /// The kernel's name, e.g. "nvme0n1", "sda".
    pub name: String,
    /// The model, e.g. "WD_BLACK SN850X 4000GB".
    pub model: Option<String>,
    /// The serial number, used only to match UDisks2's data (never shown).
    pub serial: Option<String>,
    /// Size in bytes.
    pub size: u64,
    /// What it is: NVMe, SSD, HDD, USB, SD card.
    pub kind: &'static str,
    /// USB sticks, SD cards and other drives the kernel marks removable.
    pub removable: bool,
}

/// Lists the whole disks, skipping virtual ones (loop devices, zram, RAM disks, device
/// mapper) and empty card readers.
pub fn list() -> Vec<Drive> {
    list_dir("/sys/block")
        .into_iter()
        .filter(|n| {
            !["loop", "zram", "ram", "dm-", "md", "sr", "fd"]
                .iter()
                .any(|p| n.starts_with(p))
        })
        .filter_map(|name| {
            let dir = Path::new("/sys/block").join(&name);
            // `size` is in 512-byte sectors whatever the disk's real sector size.
            let size = read_u64(dir.join("size"))? * 512;
            if size == 0 {
                return None;
            }
            let real = std::fs::canonicalize(&dir).unwrap_or_default();
            let usb = real.to_string_lossy().contains("/usb");
            let removable = usb || read(dir.join("removable")).as_deref() == Some("1");
            let spins = read(dir.join("queue/rotational")).as_deref() == Some("1");
            let kind = if name.starts_with("nvme") {
                "NVMe"
            } else if name.starts_with("mmcblk") {
                "SD card"
            } else if usb {
                "USB"
            } else if spins {
                "HDD"
            } else {
                "SSD"
            };
            // NVMe keeps model and serial on the controller (`device`); SATA/USB on the
            // device folder too, as `model` and sometimes `serial`.
            let model = read(dir.join("device/model"));
            let serial = read(dir.join("device/serial"));
            Some(Drive {
                name,
                model,
                serial,
                size,
                kind,
                removable,
            })
        })
        .collect()
}

/// A drive's health as UDisks2 reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    /// Temperature in °C.
    pub celsius: Option<i64>,
    /// Hours the drive has been powered on.
    pub hours: Option<u64>,
    /// Problems the drive itself reports (NVMe critical warnings, or "SMART says failing").
    /// Empty means healthy.
    pub warnings: Vec<String>,
}

/// Health per drive, keyed by serial number (and by model as a fallback).
pub type HealthMap = HashMap<String, Health>;

/// Asks UDisks2 for every drive's health with one `busctl` call. Run in a background task;
/// `None` if busctl, D-Bus or UDisks2 isn't there.
pub fn health() -> Option<HealthMap> {
    let out = std::process::Command::new("busctl")
        .args([
            "--system",
            "--json=short",
            "call",
            "org.freedesktop.UDisks2",
            "/org/freedesktop/UDisks2",
            "org.freedesktop.DBus.ObjectManager",
            "GetManagedObjects",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_health(&String::from_utf8_lossy(&out.stdout))
}

/// Parses busctl's JSON for `GetManagedObjects`:
/// `{"type": "...", "data": [ { "/org/.../drives/X": { "interface": { "Prop": {"type": "s",
/// "data": ...} } } } ]}`.
fn parse_health(json: &str) -> Option<HealthMap> {
    let root: Value = serde_json::from_str(json).ok()?;
    let objects = root.get("data")?.get(0)?.as_object()?;
    let mut map = HealthMap::new();
    for (path, interfaces) in objects {
        if !path.contains("/drives/") {
            continue;
        }
        // A property's value, unwrapped from busctl's {"type", "data"} pair.
        let prop = |iface: &str, name: &str| -> Option<&Value> {
            interfaces.get(iface)?.get(name)?.get("data")
        };
        const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
        const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";
        const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";

        let mut health = Health {
            celsius: None,
            hours: None,
            warnings: Vec::new(),
        };
        if interfaces.get(NVME).is_some() {
            // NVMe: temperature in kelvin, hours, and a list of warning names.
            health.celsius = prop(NVME, "SmartTemperature")
                .and_then(Value::as_i64)
                .filter(|k| *k > 0)
                .map(|k| k - 273);
            health.hours = prop(NVME, "SmartPowerOnHours").and_then(Value::as_u64);
            if let Some(list) = prop(NVME, "SmartCriticalWarning").and_then(Value::as_array) {
                health.warnings = list
                    .iter()
                    .filter_map(|w| w.as_str().map(String::from))
                    .collect();
            }
        } else if interfaces.get(ATA).is_some() {
            // SATA: temperature in kelvin (a float), power-on time in seconds.
            health.celsius = prop(ATA, "SmartTemperature")
                .and_then(Value::as_f64)
                .filter(|k| *k > 0.0)
                .map(|k| (k - 273.15).round() as i64);
            health.hours = prop(ATA, "SmartPowerOnSeconds")
                .and_then(Value::as_u64)
                .filter(|s| *s > 0)
                .map(|s| s / 3600);
            if prop(ATA, "SmartFailing").and_then(Value::as_bool) == Some(true) {
                health
                    .warnings
                    .push("SMART says the drive is failing".into());
            }
        } else {
            continue;
        }
        let text = |name: &str| {
            prop(DRIVE, name)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        if let Some(serial) = text("Serial") {
            map.insert(serial, health.clone());
        }
        if let Some(model) = text("Model") {
            map.entry(model).or_insert(health);
        }
    }
    Some(map)
}

/// The health entry for `drive`: by serial number, else by model.
pub fn health_of<'a>(map: &'a HealthMap, drive: &Drive) -> Option<&'a Health> {
    drive
        .serial
        .as_ref()
        .and_then(|s| map.get(s))
        .or_else(|| drive.model.as_ref().and_then(|m| map.get(m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{"type":"a{oa{sa{sv}}}","data":[{
      "/org/freedesktop/UDisks2/drives/WD_SN850X":{
        "org.freedesktop.UDisks2.Drive":{"Model":{"type":"s","data":"WD_BLACK SN850X 4000GB"},
                                         "Serial":{"type":"s","data":"TEST-SERIAL-0001"}},
        "org.freedesktop.UDisks2.NVMe.Controller":{"SmartTemperature":{"type":"q","data":321},
          "SmartPowerOnHours":{"type":"t","data":3558},
          "SmartCriticalWarning":{"type":"as","data":[]}}},
      "/org/freedesktop/UDisks2/drives/Old_HDD":{
        "org.freedesktop.UDisks2.Drive":{"Model":{"type":"s","data":"Old HDD"},"Serial":{"type":"s","data":""}},
        "org.freedesktop.UDisks2.Drive.Ata":{"SmartTemperature":{"type":"d","data":313.15},
          "SmartPowerOnSeconds":{"type":"t","data":36000},"SmartFailing":{"type":"b","data":true}}},
      "/org/freedesktop/UDisks2/drives/Macropad":{
        "org.freedesktop.UDisks2.Drive":{"Model":{"type":"s","data":"Macropad RP2040"}}},
      "/org/freedesktop/UDisks2/block_devices/nvme0n1":{}
    }]}"#;

    #[test]
    fn nvme_and_ata_health_are_read() {
        let map = parse_health(JSON).unwrap();
        let nvme = &map["TEST-SERIAL-0001"];
        assert_eq!(nvme.celsius, Some(48));
        assert_eq!(nvme.hours, Some(3558));
        assert!(nvme.warnings.is_empty());
        // No serial: found by model instead.
        let hdd = &map["Old HDD"];
        assert_eq!(hdd.celsius, Some(40));
        assert_eq!(hdd.hours, Some(10));
        assert_eq!(hdd.warnings.len(), 1);
        // A drive with no SMART interface has no entry.
        assert!(!map.contains_key("Macropad RP2040"));
    }

    #[test]
    fn health_matches_by_serial_then_model() {
        let map = parse_health(JSON).unwrap();
        let drive = |serial: Option<&str>, model: &str| Drive {
            name: "x".into(),
            model: Some(model.into()),
            serial: serial.map(String::from),
            size: 1,
            kind: "NVMe",
            removable: false,
        };
        assert!(health_of(&map, &drive(Some("TEST-SERIAL-0001"), "other")).is_some());
        assert!(health_of(&map, &drive(None, "Old HDD")).is_some());
        assert!(health_of(&map, &drive(None, "Unknown")).is_none());
    }

    #[test]
    fn garbage_is_none() {
        assert!(parse_health("not json").is_none());
    }

    #[test]
    fn listing_this_machine_skips_virtual_disks() {
        for d in list() {
            assert!(
                !d.name.starts_with("zram") && !d.name.starts_with("loop"),
                "{}",
                d.name
            );
        }
    }
}
