//! The Overview view's panels: System (logo and facts) and Usage (live gauges).
//!
//! **Keeping idle CPU low:** nothing here runs a program or scans a directory. Each tick
//! (once a second, and only while the Overview is on screen) reads three small kernel files:
//! `/proc/stat` for CPU use, `/proc/meminfo` for RAM, and `/proc/uptime`. Disk space changes
//! slowly, so it is re-read only every [`DISK_EVERY`] ticks. Slow facts (kernel, CPU model,
//! install date) are read once, and again only on `r`.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use sysinfo::{DiskRefreshKind, Disks, MemoryRefreshKind, System};

use crate::facts::{self, Installed};
use crate::logo::{self, Art, Logo};
use crate::os::OsRelease;
use crate::panel::{Ctx, Panel, Size};
use crate::widgets::{self, GaugeColumns};

// ---------------------------------------------------------------------------------------
// System: the distro logo beside OS, kernel, desktop, uptime, OS age and CPU.
// ---------------------------------------------------------------------------------------

/// The labels of the System panel's rows, in order. Also sets how many rows it has.
const FACT_LABELS: [&str; 6] = ["OS", "Kernel", "Desktop", "Uptime", "OS age", "CPU"];

/// The columns between the logo and the facts.
const LOGO_GAP: u16 = 3;

/// The fewest columns the facts need beside a logo; narrower than this, the logo is dropped.
const MIN_FACTS_WIDTH: u16 = 32;

/// Rows the large logo leaves for the Usage card below it. The large logo is only used if
/// the window is tall enough to show both, so the gauges are never pushed off screen.
const ROOM_FOR_USAGE: u16 = 8;

/// The distro logo and the facts about the OS.
pub struct SystemPanel {
    /// The distro's identity from os-release.
    os: OsRelease,
    /// The logo picked for that distro (its colours are looked up per theme).
    logo: &'static Logo,
    /// The logo's large art, parsed once.
    large: Art,
    /// The logo's small art, parsed once.
    small: Art,
    /// The running kernel.
    kernel: Option<String>,
    /// The desktop or window manager.
    desktop: Option<String>,
    /// The CPU model and thread count.
    cpu: Option<String>,
    /// The estimated install date.
    installed: Option<Installed>,
    /// Time since boot, updated every tick.
    uptime: Option<Duration>,
}

impl SystemPanel {
    /// Reads the OS identity and picks its logo. The other facts load on the first refresh.
    pub fn new() -> SystemPanel {
        let os = OsRelease::load();
        let logo = logo::pick(&os);
        SystemPanel {
            large: Art::parse(logo.large),
            small: Art::parse(logo.small),
            os,
            logo,
            kernel: None,
            desktop: None,
            cpu: None,
            installed: None,
            uptime: None,
        }
    }

    /// The art that fits in a card `width` columns wide and `height` rows tall (both measured
    /// inside the border), or `None` when there's no room for a logo beside the facts.
    fn art_for(&self, width: u16, height: u16) -> Option<&Art> {
        let fits = |art: &Art| width >= art.width + LOGO_GAP + MIN_FACTS_WIDTH;
        if fits(&self.large) && height >= self.large.height() {
            Some(&self.large)
        } else if fits(&self.small) && height >= self.small.height() {
            Some(&self.small)
        } else {
            None
        }
    }

    /// The facts as (label, value) pairs, in [`FACT_LABELS`] order.
    fn facts(&self) -> [Option<String>; 6] {
        let age = self.installed.map(|i| {
            let today = chrono::Local::now().date_naive();
            format!(
                "{} (since {})",
                facts::format_age(i.date, today),
                i.date.format("%Y-%m-%d")
            )
        });
        [
            Some(self.os.pretty_name.clone()),
            self.kernel.clone(),
            self.desktop.clone(),
            self.uptime.map(facts::format_duration),
            age,
            self.cpu.clone(),
        ]
    }
}

impl Default for SystemPanel {
    fn default() -> Self {
        SystemPanel::new()
    }
}

impl Panel for SystemPanel {
    fn title(&self) -> &str {
        "System"
    }

    /// Full width. As tall as the large logo when the window has room for it and the Usage
    /// card, else as tall as the small logo, else just the facts.
    fn size(&self, available: Rect) -> Size {
        // Inside the border (2) and the padding (1 each side).
        let inner_width = available.width.saturating_sub(4);
        let facts = FACT_LABELS.len() as u16;
        let large_room = self.large.height() + 2 + ROOM_FOR_USAGE;
        let art = if available.height >= large_room {
            self.art_for(inner_width, self.large.height())
        } else {
            self.art_for(inner_width, self.small.height())
        };
        let rows = art.map_or(facts, |a| a.height().max(facts));
        Size {
            height: rows + 2,
            wide: true,
        }
    }

    fn refresh(&mut self) {
        self.os = OsRelease::load();
        self.kernel = facts::kernel();
        self.desktop = facts::desktop();
        self.cpu = facts::cpu_model();
        self.installed = facts::installed();
        self.uptime = facts::uptime();
    }

    fn tick(&mut self) {
        self.uptime = facts::uptime();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let theme = ctx.theme;

        // Split off the logo column, if one fits.
        let art = self.art_for(area.width, area.height);
        let facts_area = match art {
            Some(art) => {
                let [logo_area, _, rest] = Layout::horizontal([
                    Constraint::Length(art.width),
                    Constraint::Length(LOGO_GAP),
                    Constraint::Min(0),
                ])
                .areas(area);
                // Centre the logo vertically in its column.
                let top = logo_area.y + (logo_area.height.saturating_sub(art.height())) / 2;
                let logo_area = Rect::new(logo_area.x, top, logo_area.width, art.height());
                let colors = (self.logo.colors)(theme);
                frame.render_widget(Paragraph::new(art.to_lines(colors)), logo_area);
                rest
            }
            None => area,
        };

        // The facts, centred vertically beside the logo.
        let label_width = FACT_LABELS.iter().map(|l| l.len()).max().unwrap_or(0);
        let values = self.facts();
        let lines: Vec<_> = FACT_LABELS
            .iter()
            .zip(values.iter())
            .map(|(label, value)| widgets::fact(theme, label, label_width, value.as_deref()))
            .collect();
        let rows = lines.len() as u16;
        let top = facts_area.y + facts_area.height.saturating_sub(rows) / 2;
        let facts_area = Rect::new(
            facts_area.x,
            top,
            facts_area.width,
            rows.min(facts_area.height),
        );
        frame.render_widget(Paragraph::new(lines), facts_area);
    }
}

// ---------------------------------------------------------------------------------------
// Usage: live CPU, RAM and disk gauges.
// ---------------------------------------------------------------------------------------

/// The widest a gauge label (a mount point) may get before it is cut with "…".
const MAX_LABEL: usize = 24;

/// Disk space is re-read every this many ticks (seconds), since it changes slowly.
pub const DISK_EVERY: u32 = 5;

/// One filesystem's space, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUse {
    /// Where it's mounted, e.g. "/" or "/mnt/games".
    pub mount: String,
    /// Bytes in use.
    pub used: u64,
    /// The filesystem's size in bytes.
    pub total: u64,
}

/// Whether a filesystem type is a network or user-space mount (NFS, SMB, sshfs, rclone and
/// other `fuse.*` mounts). Their free space isn't a local disk's, and asking for it can stall
/// for seconds when the connection is slow, so they are never queried. (`fuseblk`, used for
/// local NTFS and exFAT drives, is a real disk and is kept.)
pub fn is_network_fs(fs: &str) -> bool {
    const NETWORK: [&str; 10] = [
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "smbfs",
        "sshfs",
        "9p",
        "davfs",
        "ceph",
        "glusterfs",
    ];
    fs.starts_with("fuse.") || NETWORK.contains(&fs)
}

/// What [`pick_disks`] needs to know about one mounted filesystem.
#[derive(Debug, Clone)]
pub struct Mounted {
    /// The device, e.g. "/dev/nvme0n1p2". btrfs subvolumes share one.
    pub device: String,
    /// The mount point.
    pub mount: String,
    /// Whether the kernel marks the drive as removable (USB sticks, the RP2040 macropad).
    pub removable: bool,
    /// Total bytes.
    pub total: u64,
    /// Free bytes.
    pub available: u64,
}

/// Mount points under these are system plumbing (EFI, runtime, snaps, containers), not
/// places you keep files, so the Overview leaves them out.
const SKIPPED_MOUNTS: [&str; 6] = ["/boot", "/efi", "/run", "/snap", "/var/lib", "/proc"];

/// The filesystems worth a gauge on the Overview: no removable drives (the Hardware view
/// lists and labels those), no system plumbing, nothing empty, and each device once. A
/// device mounted several times (btrfs subvolumes for `/`, `/home`, `/var/log`...) shows the
/// same numbers everywhere, so only its shortest mount point is kept. `/` comes first.
pub fn pick_disks(mounted: &[Mounted]) -> Vec<DiskUse> {
    let skipped = |m: &str| {
        SKIPPED_MOUNTS
            .iter()
            .any(|s| m == *s || m.starts_with(&format!("{s}/")))
    };
    let mut candidates: Vec<&Mounted> = mounted
        .iter()
        .filter(|m| !m.removable && m.total > 0 && !skipped(&m.mount))
        .collect();
    // Shortest mount point first, so "/" wins over "/home" for the same device.
    candidates.sort_by(|a, b| (a.mount.len(), &a.mount).cmp(&(b.mount.len(), &b.mount)));
    let mut seen: Vec<&str> = Vec::new();
    let mut picked = Vec::new();
    for m in candidates {
        if seen.contains(&m.device.as_str()) {
            continue;
        }
        seen.push(&m.device);
        picked.push(DiskUse {
            mount: m.mount.clone(),
            used: m.total.saturating_sub(m.available),
            total: m.total,
        });
    }
    picked
}

/// The live usage gauges.
pub struct UsagePanel {
    /// sysinfo's view of CPU and memory; `None` if it couldn't start (then the gauges say
    /// "not available").
    system: Option<System>,
    /// sysinfo's list of mounted filesystems.
    disks: Option<Disks>,
    /// CPU readings taken so far. CPU use is the change between two readings, so the first
    /// one can't give a number yet.
    cpu_samples: u32,
    /// Ticks since disk space was last read.
    ticks_since_disks: u32,
    /// The disks to draw, from the last read.
    disk_rows: Vec<DiskUse>,
}

impl UsagePanel {
    /// Starts sysinfo with nothing loaded; the first refresh fills it in.
    pub fn new() -> UsagePanel {
        UsagePanel {
            system: System::new().ok(),
            disks: None,
            cpu_samples: 0,
            ticks_since_disks: 0,
            disk_rows: Vec::new(),
        }
    }

    /// Takes a CPU and RAM reading. Only RAM is asked for (not swap), to keep it cheap.
    fn sample(&mut self) {
        if let Some(system) = &mut self.system {
            system.refresh_cpu_usage();
            system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
            self.cpu_samples = self.cpu_samples.saturating_add(1);
        }
    }

    /// Re-reads free space on the known disks and rebuilds the rows.
    fn read_disks(&mut self) {
        let Some(disks) = &mut self.disks else {
            return;
        };
        // Read free space one local disk at a time; network mounts are skipped entirely so
        // a slow server can never freeze the screen. (`Disks` derefs to a slice of `Disk`.)
        let storage = DiskRefreshKind::nothing().with_storage();
        let mut mounted = Vec::new();
        for d in disks.iter_mut() {
            if is_network_fs(&d.file_system().to_string_lossy()) {
                continue;
            }
            d.refresh_specifics(storage);
            mounted.push(Mounted {
                device: d.name().to_string_lossy().into_owned(),
                mount: d.mount_point().to_string_lossy().into_owned(),
                removable: d.is_removable(),
                total: d.total_space(),
                available: d.available_space(),
            });
        }
        self.disk_rows = pick_disks(&mounted);
        self.ticks_since_disks = 0;
    }
}

impl Default for UsagePanel {
    fn default() -> Self {
        UsagePanel::new()
    }
}

impl Panel for UsagePanel {
    fn title(&self) -> &str {
        "Usage"
    }

    /// Full width; one row each for CPU and RAM, a blank row, then one per disk.
    fn size(&self, _available: Rect) -> Size {
        let disks = self.disk_rows.len().max(1) as u16;
        Size {
            height: 2 + 2 + 1 + disks,
            wide: true,
        }
    }

    /// Re-lists the mounted filesystems (picking up new mounts) and takes fresh readings.
    /// The list is read without sizes; [`UsagePanel::read_disks`] then reads only local ones.
    fn refresh(&mut self) {
        self.disks = Disks::new_with_refreshed_list_specifics(DiskRefreshKind::nothing()).ok();
        self.read_disks();
        self.sample();
    }

    fn tick(&mut self) {
        self.sample();
        self.ticks_since_disks += 1;
        if self.ticks_since_disks >= DISK_EVERY {
            self.read_disks();
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let theme = ctx.theme;
        let w = area.width;

        // Build every row's (label, ratio, detail) first, so the columns can be sized to fit
        // them all and the bars line up.
        let mut rows: Vec<(String, Option<f64>, String)> = Vec::new();
        let measuring = self.cpu_samples < 2;
        match &self.system {
            Some(system) => {
                // CPU: no number until there are two readings to compare.
                let cpu = (!measuring).then(|| f64::from(system.global_cpu_usage()) / 100.0);
                rows.push((
                    "CPU".into(),
                    cpu,
                    format!("{} threads", system.cpus().len()),
                ));
                let (used, total) = (system.used_memory(), system.total_memory());
                rows.push((
                    "RAM".into(),
                    (total > 0).then(|| used as f64 / total as f64),
                    format!(
                        "{} / {}",
                        facts::format_bytes(used),
                        facts::format_bytes(total)
                    ),
                ));
            }
            None => {
                rows.push(("CPU".into(), None, String::new()));
                rows.push(("RAM".into(), None, String::new()));
            }
        }
        if self.disk_rows.is_empty() {
            rows.push(("Disk".into(), None, String::new()));
        }
        for disk in &self.disk_rows {
            rows.push((
                disk.mount.clone(),
                Some(disk.used as f64 / disk.total as f64),
                format!(
                    "{} / {}",
                    facts::format_bytes(disk.used),
                    facts::format_bytes(disk.total)
                ),
            ));
        }
        let columns = GaugeColumns::fit(
            rows.iter().map(|(l, _, d)| (l.as_str(), d.as_str())),
            MAX_LABEL,
        );

        let mut lines: Vec<Line> = rows
            .iter()
            .map(|(label, ratio, detail)| widgets::gauge(theme, columns, label, *ratio, detail, w))
            .collect();
        // Until the second CPU reading, say so instead of showing a misleading 0 %.
        if measuring && self.system.is_some() {
            lines[0] = widgets::fact(theme, "CPU", columns.label - 1, Some("measuring…"));
        }
        // A blank line between the CPU/RAM pair and the disks.
        lines.insert(2, Line::default());
        frame.render_widget(Paragraph::new(lines), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mounted filesystem for the tests: 100 bytes, 25 free.
    fn m(device: &str, mount: &str, removable: bool) -> Mounted {
        Mounted {
            device: device.into(),
            mount: mount.into(),
            removable,
            total: 100,
            available: 25,
        }
    }

    #[test]
    fn btrfs_subvolumes_show_once_and_root_comes_first() {
        let list = [
            m("/dev/nvme0n1p2", "/home", false),
            m("/dev/nvme0n1p2", "/var/log", false),
            m("/dev/nvme0n1p2", "/", false),
            m("/dev/nvme1n1p1", "/mnt/games", false),
        ];
        let mounts: Vec<String> = pick_disks(&list).into_iter().map(|d| d.mount).collect();
        assert_eq!(mounts, ["/", "/mnt/games"]);
    }

    #[test]
    fn removable_drives_and_system_mounts_are_left_out() {
        let list = [
            m("/dev/nvme0n1p2", "/", false),
            m("/dev/sda1", "/run/media/me/CIRCUITPY", true),
            m("/dev/sdb1", "/mnt/usb", true),
            m("/dev/nvme0n1p1", "/boot", false),
            m("/dev/nvme0n1p9", "/boot/efi", false),
            m("/dev/loop0", "/snap/core/1", false),
        ];
        let picked = pick_disks(&list);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].used, 75);
        // "/bootleg" is not under "/boot".
        let picked = pick_disks(&[m("/dev/x", "/bootleg", false)]);
        assert_eq!(picked.len(), 1);
    }

    #[test]
    fn network_and_fuse_mounts_count_as_network_but_fuseblk_does_not() {
        for fs in ["fuse.rclone", "fuse.sshfs", "nfs4", "cifs"] {
            assert!(is_network_fs(fs), "{fs}");
        }
        for fs in ["btrfs", "ext4", "fuseblk", "vfat"] {
            assert!(!is_network_fs(fs), "{fs}");
        }
    }

    #[test]
    fn empty_filesystems_are_left_out() {
        let mut empty = m("/dev/x", "/data", false);
        empty.total = 0;
        assert!(pick_disks(&[empty]).is_empty());
    }

    #[test]
    fn system_panel_drops_the_logo_when_narrow() {
        let panel = SystemPanel::new();
        assert!(panel.art_for(200, 40).is_some());
        assert!(panel.art_for(20, 40).is_none());
        // Too short for the large logo: the small one.
        let small = panel.art_for(200, panel.small.height());
        assert_eq!(small.map(Art::height), Some(panel.small.height()));
    }

    #[test]
    fn system_panel_uses_the_large_logo_only_with_room_for_usage() {
        let panel = SystemPanel::new();
        let tall = panel.size(Rect::new(0, 0, 200, 60)).height;
        let short = panel.size(Rect::new(0, 0, 200, 24)).height;
        assert_eq!(tall, panel.large.height().max(6) + 2);
        assert!(short < tall);
    }
}
