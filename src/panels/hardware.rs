//! The Hardware view's panels: CPU, GPUs, Memory, Drives, Network and Temperatures.
//!
//! Each panel builds its text in one `lines` function, which both `size` (to know how tall
//! the card must be) and `render` use, so the card always fits its content exactly.
//!
//! **Never freezing:** per-second ticks only read `/proc` and `/sys`. The slow or risky
//! work runs in background tasks and the panels show its last answer: free space on mounts
//! ([`mounts::probe`], with "not responding" after two seconds), drive health from UDisks2,
//! GPU names from `lspci`, and the optional public IP lookup.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use sysinfo::{CpuRefreshKind, System};

use crate::background::Task;
use crate::config::Config;
use crate::facts;
use crate::hw::drives::{self, Drive, HealthMap};
use crate::hw::gpu::{self, Gpu, GpuLive, GpuName};
use crate::hw::memory::{self, Module, Usage};
use crate::hw::network::{self, Interface};
use crate::hw::sensors::{self, Chip};
use crate::hw::{read, read_i64};
use crate::mounts::{self, Kind, Mount, SpaceState};
use crate::panel::{CARD_CHROME, Ctx, Panel, Size, card_height, card_width};
use crate::privacy::{self, Private};
use crate::theme::{Card, Theme, color};
use crate::widgets::{self, GaugeColumns, Look};

use super::lists::{bold, note, summary};

/// A muted line of text.
fn muted(theme: &Theme, text: impl Into<String>) -> Line<'static> {
    Line::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// Text in the given colour.
fn colored(text: impl Into<String>, rgb: crate::theme::Rgb) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color(rgb)))
}

/// A temperature as "53°C", coloured by how close it is to `limit` (the chip's own critical
/// point), or by fixed steps (under 60 ok, under 80 warm, else hot) when there's none.
fn temperature(theme: &Theme, celsius: f64, limit: Option<f64>) -> Span<'static> {
    let level = match limit {
        Some(limit) if limit > 0.0 => widgets::level_color(theme, celsius / limit),
        _ if celsius < 60.0 => theme.ok,
        _ if celsius < 80.0 => theme.warn,
        _ => theme.danger,
    };
    colored(format!("{celsius:.0}°C"), level)
}

// ---------------------------------------------------------------------------------------
// CPU: summary line and a per-core heatmap.
// ---------------------------------------------------------------------------------------

/// One heatmap cell is " 23%" (4 columns) plus a 1-column gap.
const CELL_WIDTH: u16 = 4;

/// CPU model, average clock, temperature, load, and each core's use as a coloured cell.
pub struct CpuPanel {
    /// sysinfo's per-core usage and frequency; `None` if it couldn't start.
    system: Option<System>,
    /// Readings taken so far (usage needs two to compare).
    samples: u32,
    /// The CPU's model name.
    model: Option<String>,
    /// The CPU package temperature sensor file, found on refresh.
    temp_file: Option<PathBuf>,
    /// The last CPU temperature in °C.
    celsius: Option<f64>,
    /// 1, 5 and 15 minute load averages.
    load: Option<[f64; 3]>,
}

impl CpuPanel {
    /// A CPU panel with nothing read yet.
    pub fn new() -> CpuPanel {
        CpuPanel {
            system: System::new().ok(),
            samples: 0,
            model: None,
            temp_file: None,
            celsius: None,
            load: None,
        }
    }

    /// Takes a usage and frequency reading, plus temperature and load.
    fn sample(&mut self) {
        if let Some(system) = &mut self.system {
            system.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage().with_frequency());
            self.samples = self.samples.saturating_add(1);
        }
        self.celsius = self
            .temp_file
            .as_ref()
            .and_then(read_i64)
            .map(|m| m as f64 / 1000.0);
        self.load = read("/proc/loadavg").and_then(|t| parse_loadavg(&t));
    }

    /// How many heatmap cells fit across `width` columns.
    fn cells_per_row(width: u16) -> usize {
        usize::from(((width + 1) / (CELL_WIDTH + 1)).max(1))
    }

    /// How many of `count` cells to put on each row: the most that fit and make a full grid
    /// (32 threads with room for 29 give 16 + 16, and with room for 15, four rows of 8). When
    /// that would waste over half the width, as few rows as fit, spread evenly.
    fn balanced_per_row(count: usize, width: u16) -> usize {
        let fit = Self::cells_per_row(width);
        let full = (1..=fit.min(count))
            .rev()
            .find(|n| count.is_multiple_of(*n));
        if let Some(n) = full.filter(|n| n * 2 >= fit.min(count)) {
            return n;
        }
        let rows = count.div_ceil(fit).max(1);
        count.div_ceil(rows).max(1)
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(system) = &self.system else {
            return vec![muted(theme, "not available")];
        };
        let cpus = system.cpus();

        // Summary: model · clock · temperature · load, wrapping when the card is narrow.
        let mut items = vec![vec![Span::styled(
            self.model.clone().unwrap_or_else(|| "CPU".into()),
            Style::new()
                .fg(color(look.card))
                .add_modifier(Modifier::BOLD),
        )]];
        let mhz: Vec<u64> = cpus
            .iter()
            .map(|c| c.frequency())
            .filter(|f| *f > 0)
            .collect();
        if !mhz.is_empty() {
            let avg = mhz.iter().sum::<u64>() as f64 / mhz.len() as f64 / 1000.0;
            let max = *mhz.iter().max().unwrap_or(&0) as f64 / 1000.0;
            items.push(vec![colored(
                format!("{avg:.2} GHz avg, {max:.2} max"),
                theme.fg,
            )]);
        }
        if let Some(c) = self.celsius {
            items.push(vec![temperature(theme, c, Some(95.0))]);
        }
        if let Some([a, b, c]) = self.load {
            items.push(vec![colored(
                format!("load {a:.2} {b:.2} {c:.2}"),
                theme.muted,
            )]);
        }
        let mut lines = widgets::flow(
            Vec::new(),
            items,
            colored(" · ", theme.muted),
            0,
            usize::from(width),
        );
        lines.push(Line::default());

        if self.samples < 2 || cpus.is_empty() {
            lines.push(muted(theme, "measuring…"));
            return lines;
        }
        // The heatmap: one cell per thread, coloured by use.
        let per_row = Self::balanced_per_row(cpus.len(), width);
        for row in cpus.chunks(per_row) {
            let mut spans = Vec::new();
            for (n, cpu) in row.iter().enumerate() {
                if n > 0 {
                    spans.push(Span::raw(" "));
                }
                let used = f64::from(cpu.usage()) / 100.0;
                let bg = widgets::heat_color(look, used);
                spans.push(Span::styled(
                    format!("{:>3.0}%", used * 100.0),
                    Style::new()
                        .bg(color(bg))
                        .fg(color(widgets::readable_on(theme, bg))),
                ));
            }
            lines.push(Line::from(spans));
        }
        lines
    }
}

/// Parses `/proc/loadavg` ("0.52 0.61 0.70 2/1234 5678").
fn parse_loadavg(text: &str) -> Option<[f64; 3]> {
    let mut parts = text.split_whitespace().map(|p| p.parse::<f64>().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

impl Default for CpuPanel {
    fn default() -> Self {
        CpuPanel::new()
    }
}

impl Panel for CpuPanel {
    fn title(&self) -> &str {
        "CPU"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Cpu)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let width = available.width.saturating_sub(CARD_CHROME);
        Size {
            fill: false,
            height: card_height(self.lines(Look::for_measuring(), width).len()),
            wide: true,
        }
    }

    fn refresh(&mut self) {
        self.model = facts::cpu_model();
        self.temp_file = sensors::cpu_temp_input();
        self.sample();
    }

    fn tick(&mut self) {
        self.sample();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        frame.render_widget(Paragraph::new(self.lines(ctx.look(), area.width)), area);
    }
}

// ---------------------------------------------------------------------------------------
// GPUs.
// ---------------------------------------------------------------------------------------

/// Every graphics card with its name, driver and live numbers.
pub struct GpuPanel {
    /// The cards, from /sys.
    gpus: Vec<Gpu>,
    /// Each card's live numbers, same order as `gpus`.
    live: Vec<GpuLive>,
    /// Names from lspci, by short PCI address.
    names: Task<Option<HashMap<String, GpuName>>>,
}

impl GpuPanel {
    /// A GPU panel with nothing read yet.
    pub fn new() -> GpuPanel {
        GpuPanel {
            gpus: Vec::new(),
            live: Vec::new(),
            names: Task::new(),
        }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        if self.gpus.is_empty() {
            return vec![muted(theme, "No GPU found")];
        }
        let names = self.names.value().flatten().unwrap_or_default();
        let columns = GaugeColumns {
            label: 4,
            detail: 21,
        };
        let mut lines = Vec::new();
        for (n, (gpu, live)) in self.gpus.iter().zip(&self.live).enumerate() {
            if n > 0 {
                lines.push(Line::default());
            }
            // Name line: the chip name in bold, the card maker muted.
            let name = names.get(&gpu.slot);
            let title = name.map_or_else(
                || format!("{} GPU {}", gpu.vendor, gpu.device_id),
                |n| n.name.clone(),
            );
            // Word by word, so a long name wraps whole in a narrow card.
            let bold = Style::new()
                .fg(color(look.card))
                .add_modifier(Modifier::BOLD);
            let mut words: Vec<Vec<Span<'static>>> = title
                .split_whitespace()
                .map(|w| vec![Span::styled(w.to_string(), bold)])
                .collect();
            if let Some(maker) = name.and_then(|n| n.maker.clone()) {
                words.push(vec![colored(maker, theme.muted)]);
            }
            lines.extend(widgets::flow(
                Vec::new(),
                words,
                Span::raw(" "),
                0,
                usize::from(width),
            ));

            // Facts: driver · slot · main display · temperature · power · clock, wrapping
            // when the card is narrow.
            let mut items: Vec<Vec<Span<'static>>> = vec![
                vec![colored(
                    gpu.driver.clone().unwrap_or_else(|| "no driver".into()),
                    theme.muted,
                )],
                vec![colored(gpu.slot.clone(), theme.muted)],
            ];
            if gpu.boot_display {
                items.push(vec![colored("main display", theme.muted)]);
            }
            if live.asleep {
                items.push(vec![colored(
                    "asleep (not read, to save power)",
                    theme.muted,
                )]);
            }
            if let Some(c) = live.celsius {
                items.push(vec![temperature(theme, c, None)]);
            }
            if let Some(w) = live.watts {
                items.push(vec![colored(format!("{w:.0} W"), theme.fg)]);
            }
            if let Some(mhz) = live.mhz {
                items.push(vec![colored(format!("{mhz} MHz"), theme.fg)]);
            }
            lines.extend(widgets::flow(
                Vec::new(),
                items,
                colored(" · ", theme.muted),
                0,
                usize::from(width),
            ));

            if live.asleep {
                continue;
            }
            if let Some(busy) = live.busy {
                lines.push(widgets::gauge(look, columns, "Load", Some(busy), "", width));
            }
            if let Some((used, total)) = live.vram.filter(|(_, t)| *t > 0) {
                let detail = format!(
                    "{} / {}",
                    facts::format_bytes(used),
                    facts::format_bytes(total)
                );
                let ratio = used as f64 / total as f64;
                lines.push(widgets::gauge(
                    look,
                    columns,
                    "VRAM",
                    Some(ratio),
                    &detail,
                    width,
                ));
            }
            if gpu.driver.as_deref() == Some("nvidia") {
                lines.extend(note(
                    theme,
                    "Load and VRAM need NVML (planned after v1)",
                    width,
                ));
            }
        }
        lines
    }
}

impl Default for GpuPanel {
    fn default() -> Self {
        GpuPanel::new()
    }
}

impl Panel for GpuPanel {
    fn title(&self) -> &str {
        "GPUs"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Gpus)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        Size {
            fill: false,
            height: card_height(
                self.lines(Look::for_measuring(), card_width(available))
                    .len(),
            ),
            wide: false,
        }
    }

    fn refresh(&mut self) {
        self.gpus = gpu::list();
        self.live = self.gpus.iter().map(gpu::live).collect();
        self.names.start(gpu::names);
        // lspci usually answers in a few milliseconds; wait a moment so names show at once.
        self.names.wait_briefly(Duration::from_millis(150));
    }

    fn tick(&mut self) {
        self.live = self.gpus.iter().map(gpu::live).collect();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        frame.render_widget(Paragraph::new(self.lines(ctx.look(), area.width)), area);
    }
}

// ---------------------------------------------------------------------------------------
// Memory.
// ---------------------------------------------------------------------------------------

/// RAM and swap use, the modules in each slot, and module temperatures.
pub struct MemoryPanel {
    /// Last /proc/meminfo reading.
    usage: Option<Usage>,
    /// Modules from the dmidecode cache file; `None` when the file is missing.
    modules: Option<Vec<Module>>,
    /// The RAM temperature sensor files (spd5118/jc42), found on refresh.
    temp_files: Vec<PathBuf>,
    /// The last module temperatures in °C.
    temps: Vec<f64>,
    /// Whether the cache folder is missing, so the command needs a `mkdir` first.
    no_cache_dir: bool,
}

impl MemoryPanel {
    /// A memory panel with nothing read yet.
    pub fn new() -> MemoryPanel {
        MemoryPanel {
            usage: None,
            modules: None,
            temp_files: Vec::new(),
            temps: Vec::new(),
            no_cache_dir: false,
        }
    }

    /// Reads usage and module temperatures.
    fn sample(&mut self) {
        self.usage = memory::usage();
        self.temps = self
            .temp_files
            .iter()
            .filter_map(read_i64)
            .map(|m| m as f64 / 1000.0)
            .collect();
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, screenshot: bool, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let columns = GaugeColumns {
            label: 4,
            detail: 21,
        };
        let mut lines = Vec::new();
        match self.usage {
            Some(u) if u.total > 0 => {
                let used = u.total.saturating_sub(u.available);
                let detail = format!(
                    "{} / {}",
                    facts::format_bytes(used),
                    facts::format_bytes(u.total)
                );
                let ratio = used as f64 / u.total as f64;
                lines.push(widgets::gauge(
                    look,
                    columns,
                    "RAM",
                    Some(ratio),
                    &detail,
                    width,
                ));
                if u.swap_total > 0 {
                    let used = u.swap_total.saturating_sub(u.swap_free);
                    let detail = format!(
                        "{} / {}",
                        facts::format_bytes(used),
                        facts::format_bytes(u.swap_total)
                    );
                    let ratio = used as f64 / u.swap_total as f64;
                    lines.push(widgets::gauge(
                        look,
                        columns,
                        "Swap",
                        Some(ratio),
                        &detail,
                        width,
                    ));
                }
            }
            _ => lines.push(widgets::gauge(look, columns, "RAM", None, "", width)),
        }
        lines.push(Line::default());

        match &self.modules {
            Some(modules) => {
                let installed: Vec<&Module> = modules.iter().filter(|m| m.size.is_some()).collect();
                // Summary: slots used, type and speed (from the first module that says).
                let slots = format!("{} of {}", installed.len(), modules.len());
                let mut pairs = vec![(slots, "slots used")];
                pairs.extend(
                    installed
                        .iter()
                        .find_map(|m| m.kind.clone())
                        .map(|k| (k, "")),
                );
                pairs.extend(
                    installed
                        .iter()
                        .find_map(|m| m.speed.clone())
                        .map(|s| (s, "")),
                );
                lines.extend(summary(theme, &pairs, width));
                for m in installed {
                    // Slot name in the card colour, size bright, maker and part muted.
                    let mut maker = String::new();
                    for part in [&m.maker, &m.part].into_iter().flatten() {
                        maker.push(' ');
                        maker.push_str(part);
                    }
                    let lead = bold(look.card, format!("{:<8} ", m.locator));
                    let indent = lead.width();
                    let mut items = vec![vec![
                        colored(m.size.clone().unwrap_or_default(), theme.fg),
                        colored(maker, theme.muted),
                    ]];
                    if let Some(serial) = &m.serial {
                        let shown = privacy::shown(serial, Private::Serial, screenshot);
                        items.push(vec![colored(format!("S/N {shown}"), theme.muted)]);
                    }
                    lines.extend(widgets::flow(
                        vec![lead],
                        items,
                        colored(" · ", theme.muted),
                        indent,
                        usize::from(width),
                    ));
                }
            }
            None => {
                // The cache file is missing: show how to make it.
                lines.push(muted(theme, "For speed and slots, run once:"));
                lines.extend(widgets::save_command(
                    look,
                    self.no_cache_dir,
                    "sudo dmidecode -t memory",
                    "> ~/.cache/tuxforge/memory.txt",
                    width,
                ));
                lines.push(muted(theme, "then press r."));
            }
        }

        if !self.temps.is_empty() {
            lines.push(Line::default());
            let mut spans = vec![bold(look.card, "Module temps  ")];
            for (n, c) in self.temps.iter().enumerate() {
                if n > 0 {
                    spans.push(colored(" · ", theme.muted));
                }
                spans.push(temperature(theme, *c, Some(85.0)));
            }
            lines.push(Line::from(spans));
        }
        lines
    }
}

impl Default for MemoryPanel {
    fn default() -> Self {
        MemoryPanel::new()
    }
}

impl Panel for MemoryPanel {
    fn title(&self) -> &str {
        "Memory"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Memory)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        Size {
            fill: false,
            height: card_height(
                self.lines(Look::for_measuring(), false, card_width(available))
                    .len(),
            ),
            wide: false,
        }
    }

    fn refresh(&mut self) {
        self.modules = memory::modules(&memory::cache_path());
        self.no_cache_dir = !crate::config::cache_dir().is_dir();
        self.temp_files = sensors::ram_temp_inputs();
        self.sample();
    }

    fn tick(&mut self) {
        self.sample();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.screenshot, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Drives: physical disks with health, then every mounted filesystem.
// ---------------------------------------------------------------------------------------

/// Local mounts are re-checked for free space this often.
const LOCAL_SPACE_EVERY: Duration = Duration::from_secs(5);

/// Network mounts are re-checked less often, to go easy on the server.
const NETWORK_SPACE_EVERY: Duration = Duration::from_secs(30);

/// Drive health is re-read from UDisks2 this often (and on `r`).
const HEALTH_EVERY: Duration = Duration::from_secs(600);

/// Physical drives with health, and every mount (local, removable and network) with space.
pub struct DrivesPanel {
    /// Whole disks from /sys/block.
    drives: Vec<Drive>,
    /// Drive health from UDisks2, by serial or model.
    health: Task<Option<HealthMap>>,
    /// Mounts, one per filesystem, with the other points that share it.
    mounts: Vec<(Mount, Vec<String>)>,
    /// When the mount list was last read.
    listed_at: Instant,
}

impl DrivesPanel {
    /// A drives panel with nothing read yet.
    pub fn new() -> DrivesPanel {
        DrivesPanel {
            drives: Vec::new(),
            health: Task::new(),
            mounts: Vec::new(),
            listed_at: Instant::now(),
        }
    }

    /// Re-reads the mount list (cheap: /proc/self/mounts) and asks for any space checks
    /// that are due. Never waits for them.
    fn update_mounts(&mut self) {
        let all: Vec<Mount> = mounts::read()
            .into_iter()
            .filter(|m| !mounts::is_system_point(&m.point))
            .collect();
        self.mounts = mounts::dedupe(&all);
        self.listed_at = Instant::now();
        for (m, _) in &self.mounts {
            let every = if m.kind == Kind::Network {
                NETWORK_SPACE_EVERY
            } else {
                LOCAL_SPACE_EVERY
            };
            mounts::probe().request(&m.point, every);
        }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, screenshot: bool, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let mut lines = Vec::new();

        // Disks: name, model, size, type, then health or a "removable" tag.
        let health = self.health.value();
        let name_width = self.drives.iter().map(|d| d.name.len()).max().unwrap_or(0);
        let model_width = self
            .drives
            .iter()
            .map(|d| d.model.as_deref().unwrap_or("").chars().count())
            .max()
            .unwrap_or(0)
            .min(28);
        let sizes: Vec<String> = self
            .drives
            .iter()
            .map(|d| facts::format_bytes(d.size))
            .collect();
        let size_width = sizes.iter().map(String::len).max().unwrap_or(0);
        let kind_width = self.drives.iter().map(|d| d.kind.len()).max().unwrap_or(0);
        for (d, size) in self.drives.iter().zip(sizes) {
            let lead = vec![
                Span::styled(
                    format!("{:<name_width$}  ", d.name),
                    Style::new()
                        .fg(color(look.card))
                        .add_modifier(Modifier::BOLD),
                ),
                // Model bright, size bold, type muted.
                colored(
                    format!(
                        "{:<model_width$}  ",
                        widgets::truncate(
                            d.model.as_deref().unwrap_or("unknown model"),
                            model_width
                        )
                    ),
                    theme.fg,
                ),
                Span::styled(
                    format!("{size:>size_width$}  "),
                    Style::new()
                        .fg(color(theme.fg))
                        .add_modifier(Modifier::BOLD),
                ),
                colored(format!("{:<kind_width$}  ", d.kind), theme.muted),
            ];
            let items = if d.removable {
                // A label, not a warning: in the card colour, never the status yellow.
                vec![vec![colored("removable", look.card)]]
            } else {
                self.health_items(theme, health.as_ref(), d)
            };
            // Health that doesn't fit wraps under itself.
            let indent = lead.iter().map(Span::width).sum();
            lines.extend(widgets::flow(
                lead,
                items,
                colored(" · ", theme.muted),
                indent,
                usize::from(width),
            ));
        }
        if self.drives.is_empty() {
            lines.push(muted(theme, "No drives found"));
        }
        lines.push(Line::default());

        // Mounts: one gauge per filesystem, labelled by kind.
        let rows: Vec<(String, Option<f64>, String)> = self
            .mounts
            .iter()
            .map(|(m, others)| mount_row(m, others, screenshot))
            .collect();
        let columns = GaugeColumns::fit(rows.iter().map(|(l, _, d)| (l.as_str(), d.as_str())), 26);
        // The details carry the kind labels (removable, network), so they must never be
        // dropped: when the card is too narrow for bar and details on one line, each detail
        // goes on its own indented line under its bar.
        let one_line = widgets::gauge_fits_detail(columns, width);
        for (label, ratio, detail) in &rows {
            if one_line || ratio.is_none() {
                lines.push(widgets::gauge(look, columns, label, *ratio, detail, width));
            } else {
                let bar_only = GaugeColumns {
                    detail: 0,
                    ..columns
                };
                lines.push(widgets::gauge(look, bar_only, label, *ratio, "", width));
                let indent = " ".repeat(columns.label + 1);
                lines.push(muted(theme, format!("{indent}{detail}")));
            }
        }
        lines
    }

    /// The health part of a disk's line: temperature · hours · healthy / warnings.
    fn health_items(
        &self,
        theme: &Theme,
        health: Option<&Option<HealthMap>>,
        drive: &Drive,
    ) -> Vec<Vec<Span<'static>>> {
        let map = match health {
            None if self.health.running_for().is_some() => {
                return vec![vec![colored("checking health…", theme.muted)]];
            }
            Some(Some(map)) => map,
            // busctl/UDisks2 missing, or no answer yet.
            _ => return vec![vec![colored("health not available", theme.muted)]],
        };
        let Some(h) = drives::health_of(map, drive) else {
            return vec![vec![colored("health not available", theme.muted)]];
        };
        let mut items = Vec::new();
        if let Some(c) = h.celsius {
            items.push(vec![temperature(theme, c as f64, Some(70.0))]);
        }
        if let Some(hours) = h.hours {
            items.push(vec![colored(format!("{hours} h on"), theme.muted)]);
        }
        if h.warnings.is_empty() {
            items.push(vec![colored("healthy", theme.ok)]);
        } else {
            items.push(vec![colored(
                format!("warning: {}", h.warnings.join(", ")),
                theme.danger,
            )]);
        }
        items
    }
}

/// One mount's gauge row: (label, fill, detail). The detail carries the size, filesystem
/// and a kind tag; a mount without an answer says why instead of showing a bar.
fn mount_row(m: &Mount, others: &[String], screenshot: bool) -> (String, Option<f64>, String) {
    let label = mounts::display_point(&m.point);
    let mut tags = vec![m.fs.clone()];
    if !others.is_empty() {
        tags.push(format!("+{} more", others.len()));
    }
    match m.kind {
        Kind::Removable => tags.push("removable".into()),
        Kind::Network => {
            // The share's source can name a server, so it's hidden in screenshot mode.
            let source = privacy::shown(&m.source, Private::Hostname, screenshot);
            tags.push(format!("network {source}"));
        }
        Kind::Local => {}
    }
    let tags = tags.join(", ");
    match mounts::probe().state(&m.point) {
        SpaceState::Ready(space) => (
            label,
            Some(space.ratio()),
            format!(
                "{} / {}  {tags}",
                facts::format_bytes(space.used()),
                facts::format_bytes(space.total)
            ),
        ),
        SpaceState::Checking => (label, None, format!("checking…  {tags}")),
        SpaceState::NotResponding => (label, None, format!("not responding  {tags}")),
        SpaceState::Failed => (label, None, format!("can't read  {tags}")),
    }
}

impl Default for DrivesPanel {
    fn default() -> Self {
        DrivesPanel::new()
    }
}

impl Panel for DrivesPanel {
    fn title(&self) -> &str {
        "Drives"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Drives)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let width = available.width.saturating_sub(CARD_CHROME);
        Size {
            fill: false,
            height: card_height(self.lines(Look::for_measuring(), false, width).len()),
            wide: true,
        }
    }

    fn refresh(&mut self) {
        self.drives = drives::list();
        self.health.start(drives::health);
        self.update_mounts();
        // Local disks answer in microseconds; give them (and UDisks2) a moment so the first
        // frame is complete. Network mounts that take longer just show "checking…".
        let local: Vec<&str> = self
            .mounts
            .iter()
            .filter(|(m, _)| m.kind != Kind::Network)
            .map(|(m, _)| m.point.as_str())
            .collect();
        mounts::probe().wait_briefly(&local, Duration::from_millis(150));
        self.health.wait_briefly(Duration::from_millis(250));
    }

    fn tick(&mut self) {
        if self.listed_at.elapsed() >= LOCAL_SPACE_EVERY {
            self.update_mounts();
        }
        if self.health.age().is_some_and(|age| age >= HEALTH_EVERY) {
            self.health.start(drives::health);
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.screenshot, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Network.
// ---------------------------------------------------------------------------------------

/// Addresses are re-read this often (they rarely change).
const ADDRESSES_EVERY: Duration = Duration::from_secs(5);

/// Interfaces with state, speed, traffic, addresses and MAC; and the optional public IP.
pub struct NetworkPanel {
    /// The interfaces from the last reading.
    interfaces: Vec<Interface>,
    /// IP addresses by interface.
    addresses: HashMap<String, Vec<IpAddr>>,
    /// When the addresses were last read.
    addresses_at: Instant,
    /// Each interface's byte counters at the previous reading, and when.
    previous: HashMap<String, ((u64, u64), Instant)>,
    /// Bytes per second down and up, by interface.
    rates: HashMap<String, (u64, u64)>,
    /// Whether the public IP lookup is allowed (`public_ip = on`).
    public_enabled: bool,
    /// The public IP lookup.
    public: Task<Option<String>>,
}

impl NetworkPanel {
    /// A network panel; `config` says whether the public IP may be looked up.
    pub fn new(config: &Config) -> NetworkPanel {
        NetworkPanel {
            interfaces: Vec::new(),
            addresses: HashMap::new(),
            addresses_at: Instant::now(),
            previous: HashMap::new(),
            rates: HashMap::new(),
            public_enabled: config.public_ip,
            public: Task::new(),
        }
    }

    /// Re-reads the interfaces and works out traffic rates since the last reading.
    fn sample(&mut self) {
        if self.addresses_at.elapsed() >= ADDRESSES_EVERY || self.addresses.is_empty() {
            self.addresses = network::addresses();
            self.addresses_at = Instant::now();
        }
        self.interfaces = network::list(&self.addresses);
        let now = Instant::now();
        for i in &self.interfaces {
            if let Some(((rx, tx), then)) = self.previous.get(&i.name) {
                let secs = now.duration_since(*then).as_secs_f64();
                self.rates.insert(
                    i.name.clone(),
                    (
                        network::rate(*rx, i.bytes.0, secs),
                        network::rate(*tx, i.bytes.1, secs),
                    ),
                );
            }
            self.previous.insert(i.name.clone(), (i.bytes, now));
        }
    }

    /// The panel's text at `width` columns. Each interface's facts, addresses and MAC wrap
    /// onto lines indented under its name when the card is narrow.
    fn lines(&self, look: Look, screenshot: bool, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let width = usize::from(width);
        let mut lines = Vec::new();
        let name_width = self
            .interfaces
            .iter()
            .map(|i| i.name.len())
            .max()
            .unwrap_or(0);
        let indent = name_width + 2;
        let pad = || Span::raw(" ".repeat(indent));
        let dot = || colored(" · ", theme.muted);
        // Interfaces that are up first, in name order within each group.
        let mut ordered: Vec<&Interface> = self.interfaces.iter().collect();
        ordered.sort_by_key(|i| !i.up);
        for i in ordered {
            let name = Span::styled(
                format!("{:<name_width$}  ", i.name),
                Style::new()
                    .fg(color(look.card))
                    .add_modifier(Modifier::BOLD),
            );
            if !i.up {
                lines.push(Line::from(vec![
                    name,
                    colored(format!("{} · down", i.kind), theme.muted),
                ]));
                continue;
            }
            // Type, state, speed and traffic.
            let mut items = vec![vec![
                colored(i.kind, theme.fg),
                dot(),
                colored("up", theme.ok),
            ]];
            if let Some(speed) = i.speed {
                let text = if speed >= 1000 {
                    format!("{} Gb/s", f64::from(speed) / 1000.0)
                } else {
                    format!("{speed} Mb/s")
                };
                items.push(vec![colored(text, theme.fg)]);
            }
            if let Some((down, up)) = self.rates.get(&i.name) {
                items.push(vec![colored(
                    format!(
                        "↓ {}/s  ↑ {}/s",
                        facts::format_bytes(*down),
                        facts::format_bytes(*up)
                    ),
                    theme.muted,
                )]);
            }
            lines.extend(widgets::flow(vec![name], items, dot(), indent, width));
            // Addresses, then the MAC, each hidden in screenshot mode.
            if let Some(ips) = self.addresses.get(&i.name).filter(|a| !a.is_empty()) {
                let items = ips
                    .iter()
                    .map(|ip| {
                        let ip =
                            privacy::shown(&ip.to_string(), Private::Ip, screenshot).into_owned();
                        vec![colored(ip, theme.fg)]
                    })
                    .collect();
                lines.extend(widgets::flow(Vec::new(), items, dot(), indent, width));
            }
            if let Some(mac) = &i.mac {
                let mac = privacy::shown(mac, Private::Mac, screenshot);
                lines.push(Line::from(vec![
                    pad(),
                    colored(format!("MAC {mac}"), theme.muted),
                ]));
            }
        }
        if self.interfaces.is_empty() {
            lines.push(muted(theme, "No network interfaces found"));
        }

        lines.push(Line::default());
        // The public IP, only when turned on in the config.
        let lead = vec![bold(look.card, "Public IP  ")];
        let items: Vec<Vec<Span<'static>>> = if !self.public_enabled {
            vec![
                vec![colored("off", theme.muted)],
                vec![colored("(enable in tuxforge.conf)", theme.muted)],
            ]
        } else {
            match self.public.value() {
                Some(Some(ip)) => {
                    let ip = privacy::shown(&ip, Private::Ip, screenshot).into_owned();
                    vec![vec![colored(ip, theme.fg)]]
                }
                Some(None) => vec![vec![colored("lookup failed", theme.muted)]],
                None => vec![vec![colored("checking…", theme.muted)]],
            }
        };
        lines.extend(widgets::flow(lead, items, Span::raw(" "), 11, width));
        lines
    }
}

impl Panel for NetworkPanel {
    fn title(&self) -> &str {
        "Network"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Network)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        Size {
            fill: false,
            height: card_height(
                self.lines(Look::for_measuring(), false, card_width(available))
                    .len(),
            ),
            wide: false,
        }
    }

    fn refresh(&mut self) {
        self.addresses.clear();
        self.sample();
        if self.public_enabled {
            self.public.start(network::public_ip);
        }
    }

    fn tick(&mut self) {
        self.sample();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.screenshot, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Temperatures (and fans).
// ---------------------------------------------------------------------------------------

/// Every hwmon temperature and fan, one line per chip.
pub struct SensorsPanel {
    /// The chips from the last reading.
    chips: Vec<Chip>,
}

impl SensorsPanel {
    /// A sensors panel with nothing read yet.
    pub fn new() -> SensorsPanel {
        SensorsPanel { chips: Vec::new() }
    }

    /// The panel's text at `width` columns. Each chip's readings follow its name; when they
    /// don't fit on one line they wrap onto indented lines below, never off the card.
    fn lines(&self, look: Look, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        if self.chips.is_empty() {
            return vec![muted(theme, "No sensors found")];
        }
        let width = usize::from(width);
        let name_width = self
            .chips
            .iter()
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(0)
            .min(width / 3);
        let indent = name_width + 2;
        let mut lines = Vec::new();
        for chip in &self.chips {
            // Each reading is one unbreakable item of spans.
            let mut items: Vec<Vec<Span<'static>>> = Vec::new();
            if chip.asleep {
                items.push(vec![colored("asleep", theme.muted)]);
            }
            // One reading on a chip needs no label; several are labelled.
            let labelled = chip.temps.len() > 1;
            for t in &chip.temps {
                let mut item = Vec::new();
                if labelled {
                    item.push(colored(format!("{} ", t.label), theme.muted));
                }
                item.push(temperature(theme, t.celsius, t.limit));
                items.push(item);
            }
            for rpm in &chip.fans {
                items.push(vec![colored(format!("fan {rpm} rpm"), theme.muted)]);
            }

            // The name, then the readings, wrapping onto indented lines when full. A name too
            // long for the column still shows whole: its readings follow on the same line if
            // they all fit, or else start on the next one, lined up with the others.
            let name = bold(look.card, format!("{:<name_width$}  ", chip.name));
            let readings: usize = items.iter().flatten().map(Span::width).sum::<usize>()
                + 2 * items.len().saturating_sub(1);
            let lead = if name.width() > indent && name.width() + readings > width {
                lines.push(Line::from(name));
                Vec::new()
            } else {
                vec![name]
            };
            lines.extend(widgets::flow(lead, items, Span::raw("  "), indent, width));
        }
        lines
    }
}

impl Default for SensorsPanel {
    fn default() -> Self {
        SensorsPanel::new()
    }
}

impl Panel for SensorsPanel {
    fn title(&self) -> &str {
        "Temperatures"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Temperatures)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        Size {
            fill: false,
            height: card_height(
                self.lines(Look::for_measuring(), card_width(available))
                    .len(),
            ),
            wide: false,
        }
    }

    fn refresh(&mut self) {
        self.chips = sensors::read_all();
    }

    fn tick(&mut self) {
        self.chips = sensors::read_all();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        frame.render_widget(Paragraph::new(self.lines(ctx.look(), area.width)), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadavg_parses() {
        assert_eq!(
            parse_loadavg("0.52 0.61 0.70 2/1234 5678"),
            Some([0.52, 0.61, 0.70])
        );
        assert_eq!(parse_loadavg("junk"), None);
    }

    #[test]
    fn heatmap_cells_per_row() {
        // " 23%" + gap = 5 columns per cell; the last cell needs no gap.
        assert_eq!(CpuPanel::cells_per_row(4), 1);
        assert_eq!(CpuPanel::cells_per_row(9), 2);
        assert_eq!(CpuPanel::cells_per_row(39), 8);
        assert_eq!(CpuPanel::cells_per_row(0), 1);
    }

    #[test]
    fn heatmap_rows_are_balanced() {
        assert_eq!(CpuPanel::balanced_per_row(32, 144), 16);
        assert_eq!(CpuPanel::balanced_per_row(32, 200), 32);
        assert_eq!(CpuPanel::balanced_per_row(8, 200), 8);
        // An 80-column window: a full 8 x 4 grid, not 11 + 11 + 10.
        assert_eq!(CpuPanel::balanced_per_row(32, 76), 8);
        // Room for 5 per row: 3 rows, so 4 each.
        assert_eq!(CpuPanel::balanced_per_row(12, 24), 4);
    }

    #[test]
    fn sensor_lines_wrap_instead_of_overflowing() {
        let chip = Chip {
            name: "GPU 05:00.0".into(),
            temps: ["edge", "junction", "mem"]
                .iter()
                .map(|l| sensors::Temp {
                    label: (*l).into(),
                    celsius: 50.0,
                    limit: None,
                })
                .collect(),
            fans: vec![518],
            asleep: false,
        };
        let panel = SensorsPanel { chips: vec![chip] };
        let lines = panel.lines(Look::for_measuring(), 40);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(line.width() <= 40, "{line:?}");
        }
        let text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(text.contains("fan 518 rpm"));
    }

    #[test]
    fn long_sensor_names_are_never_cut() {
        let chip = |name: &str, labels: &[&str]| Chip {
            name: name.into(),
            temps: labels
                .iter()
                .map(|l| sensors::Temp {
                    label: (*l).into(),
                    celsius: 50.0,
                    limit: None,
                })
                .collect(),
            fans: Vec::new(),
            asleep: false,
        };
        let panel = SensorsPanel {
            chips: vec![
                chip("NVMe WD_BLACK SN850X 4000GB", &["Composite", "Sensor 1"]),
                chip("USB controller", &["temp1"]),
            ],
        };
        let lines: Vec<String> = panel
            .lines(Look::for_measuring(), 36)
            .iter()
            .map(|l| l.to_string().trim_end().to_string())
            .collect();
        assert_eq!(
            lines,
            [
                "NVMe WD_BLACK SN850X 4000GB",
                "              Composite 50°C",
                "              Sensor 1 50°C",
                "USB controller  50°C",
            ]
        );
    }

    #[test]
    fn mount_rows_are_labelled_by_kind() {
        let m = |kind, point: &str, source: &str, fs: &str| Mount {
            source: source.into(),
            point: point.into(),
            fs: fs.into(),
            kind,
        };
        let (_, _, detail) = mount_row(
            &m(Kind::Removable, "/run/media/x/USB", "/dev/sda1", "vfat"),
            &[],
            false,
        );
        assert!(detail.contains("removable"), "{detail}");
        let net = m(Kind::Network, "/mnt/nas", "nas.lan:/export", "nfs4");
        let (_, _, detail) = mount_row(&net, &[], false);
        assert!(detail.contains("network nas.lan:/export"), "{detail}");
        // Screenshot mode hides the server name.
        let (_, _, detail) = mount_row(&net, &[], true);
        assert!(!detail.contains("nas.lan"), "{detail}");
        let (_, _, detail) = mount_row(
            &m(Kind::Local, "/", "/dev/x", "btrfs"),
            &["/home".into()],
            false,
        );
        assert!(detail.contains("btrfs, +1 more"), "{detail}");
    }

    #[test]
    fn panels_build_on_this_machine() {
        let mut panels: Vec<Box<dyn Panel>> = vec![
            Box::new(CpuPanel::new()),
            Box::new(GpuPanel::new()),
            Box::new(MemoryPanel::new()),
            Box::new(DrivesPanel::new()),
            Box::new(NetworkPanel::new(&Config::default())),
            Box::new(SensorsPanel::new()),
        ];
        for p in &mut panels {
            p.refresh();
            p.tick();
            assert!(
                p.size(Rect::new(0, 0, 120, 40), "").height >= 3,
                "{}",
                p.title()
            );
        }
    }

    #[test]
    fn memory_panel_shows_the_command_when_the_cache_is_missing() {
        let panel = MemoryPanel::new();
        let text: String = panel
            .lines(Look::for_measuring(), false, 80)
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(text.contains("sudo dmidecode -t memory > ~/.cache/tuxforge/memory.txt"));
    }

    #[test]
    fn a_narrow_memory_card_splits_the_command_with_a_continuation() {
        let lines: Vec<String> = MemoryPanel::new()
            .lines(Look::for_measuring(), false, 40)
            .iter()
            .map(|l| l.to_string())
            .collect();
        assert!(
            lines
                .iter()
                .any(|l| l.ends_with("sudo dmidecode -t memory \\")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("> ~/.cache/tuxforge/memory.txt"))
        );
        for l in &lines {
            assert!(l.chars().count() <= 40, "{l:?}");
        }
    }

    #[test]
    fn memory_serials_are_hidden_in_screenshot_mode() {
        let mut panel = MemoryPanel::new();
        panel.modules = Some(memory::parse_dmidecode(
            "Memory Device\n\tSize: 32 GB\n\tLocator: DIMM_A2\n\tSerial Number: SECRET123\n",
        ));
        let text = |screenshot| -> String {
            panel
                .lines(Look::for_measuring(), screenshot, 80)
                .iter()
                .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
                .collect()
        };
        assert!(text(false).contains("SECRET123"));
        assert!(!text(true).contains("SECRET123"));
    }
}
