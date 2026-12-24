//! The Overview view's panels: System (logo and facts) and Usage (live gauges).
//!
//! **Keeping idle CPU low:** nothing here runs a program or scans a directory. Each tick
//! (once a second, and only while the Overview is on screen) reads three small kernel files:
//! `/proc/stat` for CPU use, `/proc/meminfo` for RAM, and `/proc/uptime`. Disk space changes
//! slowly, so it is re-checked every five seconds, in the background (see [`mounts`]) so a
//! slow disk can never freeze the screen. Slow facts (kernel, CPU model,
//! install date) are read once, and again only on `r`.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use sysinfo::{MemoryRefreshKind, System};

use crate::facts::{self, Installed};
use crate::logo::{self, Art, Logo};
use crate::mounts::{self, Kind, Mount, SpaceState};
use crate::os::OsRelease;
use crate::panel::{Ctx, Panel, Size};
use crate::theme::Card;
use crate::widgets::{self, GaugeColumns, Look};

// ---------------------------------------------------------------------------------------
// System: the distro logo beside OS, kernel, desktop, uptime, OS age and CPU.
// ---------------------------------------------------------------------------------------

/// The labels of the System panel's rows, in order. Also sets how many rows it has.
const FACT_LABELS: [&str; 6] = ["OS", "Kernel", "Desktop", "Uptime", "OS age", "CPU"];

/// The columns between the logo and the facts.
const LOGO_GAP: u16 = 3;

/// The fewest columns the facts need beside a logo; narrower than this, the logo is dropped.
const MIN_FACTS_WIDTH: u16 = 32;

/// Rows the large logo leaves for the cards below it: Usage (8) and a row of graphs (5). The
/// large logo is only used if the window is tall enough to show them all, so it never
/// pushes the gauges or the graphs off screen.
const ROOM_BELOW: u16 = 8 + super::graphs::MIN_HEIGHT;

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

    /// The facts as lines `width` columns wide, long ones wrapped under themselves.
    fn lines(&self, look: Look, width: u16) -> Vec<Line<'static>> {
        let label_width = FACT_LABELS.iter().map(|l| l.len()).max().unwrap_or(0);
        FACT_LABELS
            .iter()
            .zip(&self.facts())
            .flat_map(|(label, value)| {
                widgets::fact_lines(look, label, label_width, value.as_deref(), width)
            })
            .collect()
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

    /// The System card takes the GPUs colour, the one slot the Overview's graphs leave
    /// free besides Drives (Usage), so all six Overview cards differ.
    fn card(&self) -> Option<Card> {
        Some(Card::Gpus)
    }

    /// Full width. As tall as the large logo when the window has room for it and the cards
    /// below, else as tall as the small logo, else just the facts.
    fn size(&self, available: Rect, _search: &str) -> Size {
        // Inside the border (2) and the padding (1 each side).
        let inner_width = available.width.saturating_sub(4);
        let large_room = self.large.height() + 2 + ROOM_BELOW;
        let art = if available.height >= large_room {
            self.art_for(inner_width, self.large.height())
        } else {
            self.art_for(inner_width, self.small.height())
        };
        let facts_width = art.map_or(inner_width, |a| inner_width - a.width - LOGO_GAP);
        let facts = self.lines(Look::for_measuring(), facts_width).len() as u16;
        let rows = art.map_or(facts, |a| a.height().max(facts));
        Size {
            height: rows + 2,
            wide: true,
            fill: false,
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
                let colors = (self.logo.colors)(ctx.theme);
                frame.render_widget(Paragraph::new(art.to_lines(colors)), logo_area);
                rest
            }
            None => area,
        };

        // The facts, centred vertically beside the logo.
        let lines = self.lines(ctx.look(), facts_area.width);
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

/// Free space and the mount list are re-read this often, since they change slowly.
const DISK_EVERY: Duration = Duration::from_secs(5);

/// The filesystems worth a gauge on the Overview: local disks only (the Hardware view lists
/// removable and network drives too, labelled), no system plumbing like `/boot`, and each
/// filesystem once: btrfs subvolumes mounted at `/`, `/home`, `/var/log`... share the same
/// space, so only the shortest point is kept. `/` comes first.
pub fn pick_disks(all: &[Mount]) -> Vec<Mount> {
    let local: Vec<Mount> = all
        .iter()
        .filter(|m| m.kind == Kind::Local && !mounts::is_system_point(&m.point))
        .cloned()
        .collect();
    mounts::dedupe(&local).into_iter().map(|(m, _)| m).collect()
}

/// The live usage gauges.
pub struct UsagePanel {
    /// sysinfo's view of CPU and memory; `None` if it couldn't start (then the gauges say
    /// "not available").
    system: Option<System>,
    /// CPU readings taken so far. CPU use is the change between two readings, so the first
    /// one can't give a number yet.
    cpu_samples: u32,
    /// The local filesystems to draw. Their space comes from the shared background probe,
    /// so a slow disk can never freeze the screen.
    disks: Vec<Mount>,
    /// When the mount list was last read and space checks requested.
    listed_at: Instant,
}

impl UsagePanel {
    /// Starts sysinfo with nothing loaded; the first refresh fills it in.
    pub fn new() -> UsagePanel {
        UsagePanel {
            system: System::new().ok(),
            cpu_samples: 0,
            disks: Vec::new(),
            listed_at: Instant::now(),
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

    /// Re-reads the mount list (from /proc, never touching the mounts) and asks the
    /// background probe for any space checks that are due. Never waits.
    fn update_disks(&mut self) {
        self.disks = pick_disks(&mounts::read());
        self.listed_at = Instant::now();
        for disk in &self.disks {
            mounts::probe().request(&disk.point, DISK_EVERY);
        }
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

    /// The card's border is the Drives colour (the CPU and RAM graphs below have the CPU
    /// and Memory colours); its rows use the CPU, Memory and Drives colours.
    fn card(&self) -> Option<Card> {
        Some(Card::Drives)
    }

    /// Full width; one row each for CPU and RAM, a blank row, then one per disk.
    fn size(&self, _available: Rect, _search: &str) -> Size {
        let disks = self.disks.len().max(1) as u16;
        Size {
            height: 2 + 2 + 1 + disks,
            wide: true,
            fill: false,
        }
    }

    /// Re-lists the mounts and takes fresh readings. Waits a moment (at most 150 ms) so local
    /// disks, which answer in microseconds, are ready for the first frame.
    fn refresh(&mut self) {
        self.update_disks();
        let points: Vec<&str> = self.disks.iter().map(|d| d.point.as_str()).collect();
        mounts::probe().wait_briefly(&points, Duration::from_millis(150));
        self.sample();
    }

    fn tick(&mut self) {
        self.sample();
        if self.listed_at.elapsed() >= DISK_EVERY {
            self.update_disks();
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
        if self.disks.is_empty() {
            rows.push(("Disk".into(), None, String::new()));
        }
        for disk in &self.disks {
            let label = mounts::display_point(&disk.point);
            rows.push(match mounts::probe().state(&disk.point) {
                SpaceState::Ready(space) => (
                    label,
                    Some(space.ratio()),
                    format!(
                        "{} / {}",
                        facts::format_bytes(space.used()),
                        facts::format_bytes(space.total)
                    ),
                ),
                SpaceState::Checking => (label, None, "checking…".into()),
                SpaceState::NotResponding => (label, None, "not responding".into()),
                SpaceState::Failed => (label, None, "can't read".into()),
            });
        }
        let columns = GaugeColumns::fit(
            rows.iter().map(|(l, _, d)| (l.as_str(), d.as_str())),
            MAX_LABEL,
        );

        // Each row takes the colour of its Hardware card (CPU, Memory, Drives), so the two
        // views match.
        let look = |row: usize| Look {
            theme,
            card: theme.card(match row {
                0 => Card::Cpu,
                1 => Card::Memory,
                _ => Card::Drives,
            }),
        };
        let mut lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .map(|(i, (label, ratio, detail))| {
                widgets::gauge(look(i), columns, label, *ratio, detail, w)
            })
            .collect();
        // Until the second CPU reading, say so instead of showing a misleading 0 %.
        if measuring && self.system.is_some() {
            lines[0] = widgets::fact(look(0), "CPU", columns.label - 1, Some("measuring…"));
        }
        // A blank line between the CPU/RAM pair and the disks.
        lines.insert(2, Line::default());
        frame.render_widget(Paragraph::new(lines), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mount for the tests.
    fn m(source: &str, point: &str, kind: Kind) -> Mount {
        Mount {
            source: source.into(),
            point: point.into(),
            fs: "btrfs".into(),
            kind,
        }
    }

    #[test]
    fn btrfs_subvolumes_show_once_and_root_comes_first() {
        let list = [
            m("/dev/nvme0n1p2", "/home", Kind::Local),
            m("/dev/nvme0n1p2", "/var/log", Kind::Local),
            m("/dev/nvme0n1p2", "/", Kind::Local),
            m("/dev/nvme1n1p1", "/mnt/games", Kind::Local),
        ];
        let points: Vec<String> = pick_disks(&list).into_iter().map(|d| d.point).collect();
        assert_eq!(points, ["/", "/mnt/games"]);
    }

    #[test]
    fn removable_network_and_system_mounts_are_left_out() {
        let list = [
            m("/dev/nvme0n1p2", "/", Kind::Local),
            m("/dev/sda1", "/run/media/me/CIRCUITPY", Kind::Removable),
            m("GoogleDrive:", "/home/me/GoogleDrive", Kind::Network),
            m("/dev/nvme0n1p1", "/boot", Kind::Local),
            m("/dev/nvme0n1p9", "/boot/efi", Kind::Local),
        ];
        let picked = pick_disks(&list);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].point, "/");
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
        let tall = panel.size(Rect::new(0, 0, 200, 60), "").height;
        let short = panel.size(Rect::new(0, 0, 200, 24), "").height;
        assert_eq!(tall, panel.large.height().max(6) + 2);
        assert!(short < tall);
    }
}
