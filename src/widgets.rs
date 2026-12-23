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

/// One gauge row, `width` columns wide:
/// ```text
/// CPU   ██████░░░░░░░░░░░░░░  23%    32 threads
/// RAM   ██░░░░░░░░░░░░░░░░░░  11%   13.5 / 123.5 GiB
/// ```
/// `ratio` is the fill from 0.0 to 1.0, or `None` for "not available" (no bar is drawn).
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
    let width = usize::from(width);
    let label_width = columns.label;
    let label = Span::styled(
        format!("{:<label_width$} ", truncate(label, label_width)),
        Style::new()
            .fg(color(theme.accent))
            .add_modifier(Modifier::BOLD),
    );
    let Some(ratio) = ratio else {
        return Line::from(vec![
            label,
            Span::styled("not available", Style::new().fg(color(theme.muted))),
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
    let show_detail = detail_room > 0 && full_bar >= detail_room + MIN_BAR_WITH_DETAIL;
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
    fn truncate_marks_cut_text() {
        assert_eq!(truncate("/home", 10), "/home");
        assert_eq!(truncate("/run/media/long", 6), "/run/…");
        assert_eq!(truncate("abc", 0), "");
    }
}
