//! History graph cards for the Overview and Hardware views: CPU, RAM, GPU, network, disk
//! activity and CPU temperature, drawn as braille area charts in each card's colour.
//!
//! They are *fill* cards ([`Size::fill`]): they sit below the other cards, stretch to the
//! bottom of the window, and are hidden first when the window is too small. The data comes
//! from the shared [`History`], which the app samples once a second whatever view is on
//! screen, so a graph is already full when you switch to it. Drawing one is a few hundred
//! characters of arithmetic, so the graphs add next to nothing to idle CPU use.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::facts::format_bytes;
use crate::graph;
use crate::history::{Series, Shared};
use crate::panel::{Ctx, Panel, Size};
use crate::theme::{Card, Rgb, Theme, color};
use crate::widgets::Look;

/// The smallest a graph card may be: border, the label line and two rows of chart (eight
/// steps of height). Kept small so graphs use even a few spare rows.
pub(super) const MIN_HEIGHT: u16 = 5;

/// The lowest top of a network chart's scale, so an idle link doesn't magnify noise.
const NET_FLOOR: f64 = 64.0 * 1024.0;

/// The lowest top of a disk chart's scale.
const DISK_FLOOR: f64 = 1024.0 * 1024.0;

/// What a graph card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// CPU load.
    Cpu,
    /// RAM in use.
    Ram,
    /// The main GPU's load.
    Gpu,
    /// Network traffic down and up.
    Network,
    /// Disk reads and writes.
    Disk,
    /// CPU temperature.
    Temperature,
}

impl Kind {
    /// The card's title.
    fn title(self) -> &'static str {
        match self {
            Kind::Cpu => "CPU history",
            Kind::Ram => "RAM history",
            Kind::Gpu => "GPU history",
            Kind::Network => "Network history",
            Kind::Disk => "Disk activity",
            Kind::Temperature => "CPU temperature",
        }
    }

    /// The card colour: the same as the matching card on the Hardware view.
    fn card(self) -> Card {
        match self {
            Kind::Cpu => Card::Cpu,
            Kind::Ram => Card::Memory,
            Kind::Gpu => Card::Gpus,
            Kind::Network => Card::Network,
            Kind::Disk => Card::Drives,
            Kind::Temperature => Card::Temperatures,
        }
    }
}

/// One history graph card.
pub struct GraphPanel {
    /// What it graphs.
    kind: Kind,
    /// The shared history.
    history: Shared,
}

impl GraphPanel {
    /// A graph card of `kind` reading `history`.
    pub fn new(kind: Kind, history: &Shared) -> GraphPanel {
        GraphPanel {
            kind,
            history: history.clone(),
        }
    }

    /// The card's lines for an inside of `width` × `height`.
    fn lines(&self, look: Look, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let history = self.history.borrow();
        let samples = usize::from(width) * 2;
        let chart_rows = height.saturating_sub(1);
        // A muted "last 2 min" (how much time the chart spans) closes the label line.
        let span = span_label(samples);
        let mut lines = Vec::new();
        match self.kind {
            Kind::Cpu | Kind::Ram | Kind::Gpu => {
                let series = match self.kind {
                    Kind::Cpu => &history.cpu,
                    Kind::Ram => &history.ram,
                    _ => &history.gpu,
                };
                if self.kind == Kind::Gpu && !history.has_gpu() {
                    return vec![muted(theme, "No GPU that reports its load")];
                }
                let Some(now) = series.latest() else {
                    return vec![muted(theme, "Collecting…")];
                };
                let peak = series.peak(samples).unwrap_or(now);
                let word = if self.kind == Kind::Ram {
                    "used"
                } else {
                    "now"
                };
                lines.push(label(
                    theme,
                    vec![
                        bold(theme.fg, format!("{:.0}%", now * 100.0)),
                        muted_span(theme, format!(" {word} · peak ")),
                        bold(look.card, format!("{:.0}%", peak * 100.0)),
                    ],
                    &span,
                    width,
                ));
                lines.extend(graph::braille(
                    theme,
                    look.card,
                    &series.last(samples),
                    1.0,
                    width,
                    chart_rows,
                ));
            }
            Kind::Temperature => {
                let series = &history.cpu_temp;
                let Some(now) = series.latest() else {
                    return vec![muted(theme, "No CPU temperature sensor")];
                };
                let peak = series.peak(samples).unwrap_or(now);
                // The reading itself is health, so it keeps the status colour.
                let level = if now < 60.0 {
                    theme.ok
                } else if now < 80.0 {
                    theme.warn
                } else {
                    theme.danger
                };
                lines.push(label(
                    theme,
                    vec![
                        bold(level, format!("{now:.0}°C")),
                        muted_span(theme, " now · peak "),
                        bold(look.card, format!("{peak:.0}°C")),
                    ],
                    &span,
                    width,
                ));
                // Scale from 20 °C so idle-to-busy changes are visible, up to 100 °C.
                let shifted: Vec<Option<f64>> = series
                    .last(samples)
                    .into_iter()
                    .map(|v| v.map(|c| (c - 20.0).max(0.0)))
                    .collect();
                lines.extend(graph::braille(
                    theme, look.card, &shifted, 80.0, width, chart_rows,
                ));
            }
            Kind::Network | Kind::Disk => {
                let (first, second, floor, names) = if self.kind == Kind::Network {
                    (&history.net_down, &history.net_up, NET_FLOOR, ["↓ ", "↑ "])
                } else {
                    (
                        &history.disk_read,
                        &history.disk_write,
                        DISK_FLOOR,
                        ["read ", "write "],
                    )
                };
                lines.extend(two_series(
                    look,
                    [first, second],
                    names,
                    floor,
                    &span,
                    width,
                    chart_rows,
                ));
            }
        }
        lines
    }
}

/// A card graphing two rates (down/up, read/write) on one scale: a label line with both
/// current values, then the first chart above the second. The second uses a lighter shade
/// of the card colour, matched in the label.
fn two_series(
    look: Look,
    series: [&Series; 2],
    names: [&str; 2],
    floor: f64,
    span: &str,
    width: u16,
    rows: u16,
) -> Vec<Line<'static>> {
    let theme = look.theme;
    let samples = usize::from(width) * 2;
    let colours = [look.card, look.card.lerp(theme.fg, 0.45)];
    if series[0].latest().is_none() {
        return vec![muted(theme, "Collecting…")];
    }
    // One scale for both, so they can be compared.
    let top = series
        .iter()
        .filter_map(|s| s.peak(samples))
        .fold(floor, f64::max);
    // Both values, in the fullest wording that fits: "read 1.2 MiB/s", then "r 1.2 MiB/s",
    // then without the decimals.
    let values = |short_names: bool, whole: bool| {
        let mut spans = Vec::new();
        for (i, s) in series.iter().enumerate() {
            if i > 0 {
                spans.push(muted_span(theme, "  "));
            }
            let name = if short_names {
                names[i].chars().take(1).chain([' ']).collect()
            } else {
                names[i].to_string()
            };
            let mut value = rate(s.latest().unwrap_or(0.0));
            if whole && let Some((number, unit)) = value.split_once('.') {
                value = format!(
                    "{number}{}",
                    unit.trim_start_matches(|c: char| c.is_ascii_digit())
                );
            }
            spans.push(Span::styled(name, Style::new().fg(color(colours[i]))));
            spans.push(bold(theme.fg, value));
        }
        spans
    };
    let mut spans = [(false, false), (true, false)]
        .into_iter()
        .map(|(short, whole)| values(short, whole))
        .find(|s| s.iter().map(Span::width).sum::<usize>() <= usize::from(width))
        .unwrap_or_else(|| values(true, true));
    // The scale only when it fits; the values matter more.
    let scale = format!(" · scale {}", rate(top));
    let used: usize = spans.iter().map(Span::width).sum();
    if used + scale.chars().count() <= usize::from(width) {
        spans.push(muted_span(theme, scale));
    }
    let mut lines = vec![label(theme, spans, span, width)];
    let upper = rows.div_ceil(2);
    lines.extend(graph::braille(
        theme,
        colours[0],
        &series[0].last(samples),
        top,
        width,
        upper,
    ));
    lines.extend(graph::braille(
        theme,
        colours[1],
        &series[1].last(samples),
        top,
        width,
        rows - upper,
    ));
    lines
}

/// "1.2 MiB/s".
fn rate(bytes_per_second: f64) -> String {
    format!("{}/s", format_bytes(bytes_per_second as u64))
}

/// How long `samples` seconds is, as "last 90 s", "last 4 min".
fn span_label(samples: usize) -> String {
    if samples < 120 {
        format!("last {samples} s")
    } else {
        format!("last {} min", samples / 60)
    }
}

/// A label line: `spans`, then `right` pushed to the right edge when there's room.
fn label(theme: &Theme, mut spans: Vec<Span<'static>>, right: &str, width: u16) -> Line<'static> {
    let used: usize = spans.iter().map(Span::width).sum();
    let room = usize::from(width).saturating_sub(used);
    if room > right.len() + 2 {
        spans.push(muted_span(theme, format!("{right:>room$}")));
    }
    Line::from(spans)
}

/// Bold text in `rgb`.
fn bold(rgb: Rgb, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new().fg(color(rgb)).add_modifier(Modifier::BOLD),
    )
}

/// Muted text.
fn muted_span(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// A muted line.
fn muted(theme: &Theme, text: &str) -> Line<'static> {
    Line::from(muted_span(theme, text.to_string()))
}

impl Panel for GraphPanel {
    fn title(&self) -> &str {
        self.kind.title()
    }

    fn card(&self) -> Option<Card> {
        Some(self.kind.card())
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size {
            height: MIN_HEIGHT,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), area.width, area.height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// A history with `n` identical samples in every series, for tests.
#[cfg(test)]
fn filled(n: usize, value: f64) -> Shared {
    use crate::history::History;
    let shared = History::shared();
    {
        let mut guard = shared.borrow_mut();
        let h = &mut *guard;
        for _ in 0..n {
            for s in [
                &mut h.cpu,
                &mut h.ram,
                &mut h.gpu,
                &mut h.net_down,
                &mut h.net_up,
                &mut h.disk_read,
                &mut h.disk_write,
                &mut h.cpu_temp,
            ] {
                s.push(Some(value));
            }
        }
    }
    shared
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    /// The plain text of `lines`.
    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn a_cpu_graph_fills_its_card() {
        let history = filled(200, 0.5);
        let panel = GraphPanel::new(Kind::Cpu, &history);
        let lines = panel.lines(Look::for_measuring(), 40, 6);
        let t = text(&lines);
        assert!(t.starts_with("50% now · peak 50%"), "{t}");
        assert!(t.contains("last 80 s"), "{t}");
        // A label line and five chart rows; half load fills the bottom half.
        assert_eq!(lines.len(), 6);
        assert!(text(&lines[5..]).contains('⣿'), "{t}");
        assert!(!text(&lines[1..2]).contains('⣿'), "{t}");
    }

    #[test]
    fn rates_share_one_scale_and_split_the_height() {
        let history = filled(10, 2.0 * 1024.0 * 1024.0);
        let panel = GraphPanel::new(Kind::Disk, &history);
        let t = text(&panel.lines(Look::for_measuring(), 60, 7));
        assert!(
            t.contains("read 2.0 MiB/s  write 2.0 MiB/s · scale 2.0 MiB/s"),
            "{t}"
        );
        assert_eq!(t.lines().count(), 7);
    }

    #[test]
    fn narrow_rates_get_shorter_instead_of_cut() {
        let history = filled(10, 484.9 * 1024.0);
        let first = |kind, width| {
            let lines = GraphPanel::new(kind, &history).lines(Look::for_measuring(), width, 6);
            assert!(
                lines[0].width() <= usize::from(width),
                "{width}: {}",
                lines[0]
            );
            lines[0].to_string()
        };
        assert!(first(Kind::Disk, 40).starts_with("read 484.9 KiB/s  write 484.9 KiB/s"));
        assert_eq!(first(Kind::Disk, 30), "r 484.9 KiB/s  w 484.9 KiB/s");
        // The narrowest graph card (30 columns) has 26 inside.
        assert_eq!(first(Kind::Disk, 26), "r 484 KiB/s  w 484 KiB/s");
        assert_eq!(first(Kind::Network, 26), "↓ 484 KiB/s  ↑ 484 KiB/s");
    }

    #[test]
    fn empty_history_says_so() {
        let panel = GraphPanel::new(Kind::Cpu, &History::shared());
        assert!(text(&panel.lines(Look::for_measuring(), 40, 6)).contains("Collecting"));
    }
}
