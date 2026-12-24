//! Small drawing helpers shared by panels: colour-coded gauges and label/value rows.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::{Rgb, Theme, color};

/// The colour for a fill level from 0.0 to 1.0: `ok` below 60 %, `warn` below 85 %, and
/// `danger` from there up, so a nearly full disk or busy CPU stands out in every theme.
pub fn level_color(theme: &Theme, ratio: f64) -> Rgb {
    if ratio < 0.60 {
        theme.ok
    } else if ratio < 0.85 {
        theme.warn
    } else {
        theme.danger
    }
}

/// A heatmap colour for a load from 0.0 to 1.0: from the faint `selection` colour (idle)
/// through `ok` (half busy) and `warn` to `danger` (flat out), so busy cores stand out.
pub fn heat_color(theme: &Theme, load: f64) -> Rgb {
    let load = load.clamp(0.0, 1.0) as f32;
    if load < 0.5 {
        theme.selection.lerp(theme.ok, load / 0.5)
    } else if load < 0.8 {
        theme.ok.lerp(theme.warn, (load - 0.5) / 0.3)
    } else {
        theme.warn.lerp(theme.danger, (load - 0.8) / 0.2)
    }
}

/// The text colour that reads best on `background`, for text drawn on a coloured cell: the
/// theme's text or background colour, or plain black or white when a mid-tone cell (say,
/// Solarized's olive-teal at 30 % load) leaves both theme colours too faint.
pub fn readable_on(theme: &Theme, background: Rgb) -> Rgb {
    use crate::theme::contrast;
    let candidates = [theme.fg, theme.bg, Rgb(0, 0, 0), Rgb(255, 255, 255)];
    // Prefer the theme's own colours whenever they're readable (3:1 or better).
    if let Some(own) = candidates[..2]
        .iter()
        .copied()
        .filter(|c| contrast(*c, background) >= 3.0)
        .max_by(|a, b| contrast(*a, background).total_cmp(&contrast(*b, background)))
    {
        return own;
    }
    candidates
        .into_iter()
        .max_by(|a, b| contrast(*a, background).total_cmp(&contrast(*b, background)))
        .unwrap_or(theme.fg)
}

/// The narrowest a gauge bar may get before the detail text is dropped to make room.
const MIN_BAR_WITH_DETAIL: usize = 10;

/// The shared column widths of a group of gauges, so their bars and numbers line up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GaugeColumns {
    /// Width of the label column; longer labels are cut with "…".
    pub label: usize,
    /// Width of the detail column (the longest detail in the group).
    pub detail: usize,
}

impl GaugeColumns {
    /// Columns that fit every `(label, detail)` pair, with labels capped at `max_label`.
    pub fn fit<'a>(rows: impl IntoIterator<Item = (&'a str, &'a str)>, max_label: usize) -> Self {
        let mut columns = GaugeColumns {
            label: 0,
            detail: 0,
        };
        for (label, detail) in rows {
            columns.label = columns.label.max(label.chars().count());
            columns.detail = columns.detail.max(detail.chars().count());
        }
        columns.label = columns.label.min(max_label);
        columns
    }
}

/// Whether a gauge row with these `columns`, `width` wide, has room for its detail (rather
/// than dropping it to keep the bar at least [`MIN_BAR_WITH_DETAIL`] long).
pub fn gauge_fits_detail(columns: GaugeColumns, width: u16) -> bool {
    let full_bar = usize::from(width).saturating_sub(columns.label + 1 + 5);
    columns.detail == 0 || full_bar >= columns.detail + 2 + MIN_BAR_WITH_DETAIL
}

/// One gauge row, `width` columns wide:
/// ```text
/// CPU   ██████░░░░░░░░░░░░░░  23%    32 threads
/// RAM   ██░░░░░░░░░░░░░░░░░░  11%   13.5 / 123.5 GiB
/// ```
/// `ratio` is the fill from 0.0 to 1.0, or `None` when there's no number: then no bar is
/// drawn, and `detail` (say, "checking…") is shown instead, or "not available" if empty.
/// `detail` is right-aligned after the percentage. When the row is too narrow, the detail
/// column is dropped first. Rows built with the same `columns` line up exactly.
pub fn gauge(
    theme: &Theme,
    columns: GaugeColumns,
    label: &str,
    ratio: Option<f64>,
    detail: &str,
    width: u16,
) -> Line<'static> {
    // A row whose detail is empty still keeps the detail column (as blank space) when the
    // group has one, so its bar lines up with its neighbours'.
    let show_detail = columns.detail > 0 && gauge_fits_detail(columns, width);
    let width = usize::from(width);
    let label_width = columns.label;
    let label = Span::styled(
        format!("{:<label_width$} ", truncate(label, label_width)),
        Style::new()
            .fg(color(theme.accent))
            .add_modifier(Modifier::BOLD),
    );
    let Some(ratio) = ratio else {
        let text = if detail.is_empty() {
            "not available"
        } else {
            detail
        };
        return Line::from(vec![
            label,
            Span::styled(text.to_string(), Style::new().fg(color(theme.muted))),
        ]);
    };
    let ratio = ratio.clamp(0.0, 1.0);

    // The bar gets what's left after the label (+1 space) and " 100%". The detail (with its
    // two-space gap) only shows if the bar still keeps MIN_BAR_WITH_DETAIL columns.
    let full_bar = width.saturating_sub(label_width + 1 + 5);
    let detail_width = columns.detail;
    let detail_room = if detail_width == 0 {
        0
    } else {
        detail_width + 2
    };
    let bar_width = if show_detail {
        full_bar - detail_room
    } else {
        full_bar
    };

    // The filled part in the level colour, the rest as a faint track.
    let filled = ((ratio * bar_width as f64).round() as usize).min(bar_width);
    let level = color(level_color(theme, ratio));
    let mut spans = vec![
        label,
        Span::styled("█".repeat(filled), Style::new().fg(level)),
        Span::styled(
            "░".repeat(bar_width - filled),
            Style::new().fg(color(theme.border)),
        ),
        Span::styled(
            format!(" {:>3.0}%", ratio * 100.0),
            Style::new().fg(level).add_modifier(Modifier::BOLD),
        ),
    ];
    if show_detail {
        spans.push(Span::styled(
            format!("  {detail:>detail_width$}"),
            Style::new().fg(color(theme.muted)),
        ));
    }
    Line::from(spans)
}

/// A "label  value" row: the label bold in the accent colour, padded to `label_width`, then
/// the value in normal text. A missing value reads "not available" in muted text.
pub fn fact(theme: &Theme, label: &str, label_width: usize, value: Option<&str>) -> Line<'static> {
    let label = Span::styled(
        format!("{label:<label_width$}  "),
        Style::new()
            .fg(color(theme.accent))
            .add_modifier(Modifier::BOLD),
    );
    let value = match value {
        Some(v) => Span::styled(v.to_string(), Style::new().fg(color(theme.fg))),
        None => Span::styled("not available", Style::new().fg(color(theme.muted))),
    };
    Line::from(vec![label, value])
}

/// Lays `items` out after `lead` across lines `width` columns wide, the way words wrap in a
/// paragraph: an item never splits, `separator` goes between items on the same line, and
/// each new line starts indented by `indent` columns (so items line up under the first).
/// With an empty `lead`, the first line is indented too.
///
/// An item too wide to fit after the indent (a long IPv6 address in a narrow card) is
/// pulled left as far as needed to show it whole; only an item wider than the whole line
/// gets cut.
pub fn flow(
    lead: Vec<Span<'static>>,
    items: Vec<Vec<Span<'static>>>,
    separator: Span<'static>,
    indent: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut used: usize = lead.iter().map(|s| s.width()).sum();
    // Whether the current line still needs its indent (a new line, or no lead given).
    let mut needs_indent = lead.is_empty();
    let mut line = lead;
    let mut empty = true;
    for item in items {
        let item_width: usize = item.iter().map(|s| s.width()).sum();
        if !empty && used + separator.width() + item_width > width {
            lines.push(Line::from(std::mem::take(&mut line)));
            used = 0;
            needs_indent = true;
            empty = true;
        }
        if needs_indent {
            let pad = indent.min(width.saturating_sub(item_width));
            line.push(Span::raw(" ".repeat(pad)));
            used = pad;
            needs_indent = false;
        }
        if !empty {
            line.push(separator.clone());
            used += separator.width();
        }
        used += item_width;
        line.extend(item);
        empty = false;
    }
    lines.push(Line::from(line));
    lines
}

/// `text` cut to `max` characters, with "…" as the last one when something was cut.
pub fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    if max > 0 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::THEMES;

    /// The plain text of a line.
    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn levels_change_at_60_and_85_percent() {
        let t = &THEMES[0];
        assert_eq!(level_color(t, 0.0), t.ok);
        assert_eq!(level_color(t, 0.59), t.ok);
        assert_eq!(level_color(t, 0.60), t.warn);
        assert_eq!(level_color(t, 0.85), t.danger);
        assert_eq!(level_color(t, 1.0), t.danger);
    }

    #[test]
    fn gauge_fills_the_width_exactly() {
        let t = &THEMES[0];
        for width in [20u16, 40, 80] {
            let detail = "13.5 / 123.5 GiB";
            let cols = GaugeColumns::fit([("RAM", detail)], 16);
            let line = gauge(t, cols, "RAM", Some(0.5), detail, width);
            let s = text(&line);
            assert_eq!(s.chars().count(), usize::from(width), "{width}: {s:?}");
            assert!(s.contains(" 50%"));
        }
    }

    #[test]
    fn narrow_gauges_drop_the_detail_first() {
        let t = &THEMES[0];
        let cols = GaugeColumns::fit([("CPU", "32 threads")], 16);
        let wide = text(&gauge(t, cols, "CPU", Some(0.25), "32 threads", 60));
        assert!(wide.contains("32 threads"));
        let narrow = text(&gauge(t, cols, "CPU", Some(0.25), "32 threads", 24));
        assert!(!narrow.contains("threads"));
        assert!(narrow.contains("25%"));
    }

    #[test]
    fn rows_with_shared_columns_line_up() {
        let t = &THEMES[0];
        let rows = [("CPU", "32 threads"), ("/mnt/data", "1.1 TiB / 1.8 TiB")];
        let cols = GaugeColumns::fit(rows, 16);
        assert_eq!(
            cols,
            GaugeColumns {
                label: 9,
                detail: 17
            }
        );
        // The percentage sign sits in the same column on every row.
        let percent_at: Vec<usize> = rows
            .iter()
            .map(|(l, d)| {
                text(&gauge(t, cols, l, Some(0.3), d, 70))
                    .find('%')
                    .unwrap()
            })
            .collect();
        assert_eq!(percent_at[0], percent_at[1]);
    }

    #[test]
    fn missing_values_say_not_available() {
        let t = &THEMES[0];
        let cols = GaugeColumns::fit([("CPU", "")], 16);
        assert!(text(&gauge(t, cols, "CPU", None, "", 40)).contains("not available"));
        assert!(text(&fact(t, "Desktop", 7, None)).contains("not available"));
    }

    #[test]
    fn heat_runs_from_idle_to_flat_out() {
        let t = &THEMES[0];
        assert_eq!(heat_color(t, 0.0), t.selection);
        assert_eq!(heat_color(t, 0.5), t.ok);
        assert_eq!(heat_color(t, 1.0), t.danger);
    }

    #[test]
    fn readable_text_on_every_heat_colour() {
        for t in THEMES {
            for load in [0.0, 0.3, 0.6, 0.9, 1.0] {
                let bg = heat_color(t, load);
                assert!(
                    crate::theme::contrast(readable_on(t, bg), bg) >= 3.0,
                    "{} at {load}",
                    t.name
                );
            }
        }
    }

    #[test]
    fn flow_wraps_whole_items_with_an_indent() {
        let item = |s: &str| vec![Span::raw(s.to_string())];
        let lines = flow(
            vec![Span::raw("name  ")],
            vec![item("aaaa"), item("bbbb"), item("cccc")],
            Span::raw(" · "),
            6,
            20,
        );
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["name  aaaa · bbbb", "      cccc"]);
        for l in &lines {
            assert!(l.width() <= 20);
        }
    }

    #[test]
    fn flow_pulls_a_too_wide_item_left_instead_of_cutting_it() {
        let item = |s: &str| vec![Span::raw(s.to_string())];
        let lines = flow(
            Vec::new(),
            vec![item("short"), item("a-very-long-item")],
            Span::raw(" · "),
            8,
            20,
        );
        let text: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(text, ["        short", "    a-very-long-item"]);
    }

    #[test]
    fn truncate_marks_cut_text() {
        assert_eq!(truncate("/home", 10), "/home");
        assert_eq!(truncate("/run/media/long", 6), "/run/…");
        assert_eq!(truncate("abc", 0), "");
    }
}
