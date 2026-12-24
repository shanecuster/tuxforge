//! Graph drawing: braille area charts for history, and smooth horizontal bars.
//!
//! **Braille charts.** A braille character is a 2 × 4 grid of dots (U+2800 to U+28FF), so
//! each terminal cell holds two samples side by side with four steps of height each. A
//! chart `width` cells wide therefore shows the last `2 × width` samples, and `height` rows
//! give `4 × height` steps. Each sample is drawn as a column of dots filled up from the
//! bottom, so the chart reads as a filled area. Rows are shaded from the full colour at the
//! top to a dimmer shade at the bottom, a vertical gradient like the gauges' horizontal one.
//!
//! **Bars.** Horizontal bars use the eighth-width block characters (▏▎▍▌▋▊▉█) for a smooth
//! tip, and fade from a dim shade at the start to the full colour at the tip.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::theme::{Rgb, Theme, color};

/// The dot bits of a braille cell's left column, from the bottom dot up.
const LEFT: [u8; 4] = [0x40, 0x04, 0x02, 0x01];

/// The dot bits of the right column, from the bottom dot up.
const RIGHT: [u8; 4] = [0x80, 0x20, 0x10, 0x08];

/// How much dimmer the bottom row of a chart is than the top (0 = same, 1 = background).
const FADE: f32 = 0.5;

/// A filled braille chart of `samples` (oldest first), `width` × `height` cells, scaled so
/// `max` reaches the top. The newest sample is at the right edge; with fewer samples than
/// fit, the chart starts part-way across. `None` samples (no reading then) are left blank,
/// and any value above zero shows at least one dot, so a quiet but busy line is visible.
pub fn braille(
    theme: &Theme,
    rgb: Rgb,
    samples: &[Option<f64>],
    max: f64,
    width: u16,
    height: u16,
) -> Vec<Line<'static>> {
    let width = usize::from(width);
    let height = usize::from(height);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    // Dots per sample, right-aligned into the 2 × width dot columns.
    let columns = width * 2;
    let shown = &samples[samples.len().saturating_sub(columns)..];
    let steps = (height * 4) as f64;
    let mut dots: Vec<Option<usize>> = vec![None; columns - shown.len()];
    dots.extend(shown.iter().map(|s| {
        s.map(|v| {
            let scaled = if max > 0.0 { v / max } else { 0.0 };
            let n = (scaled.clamp(0.0, 1.0) * steps).round() as usize;
            if v > 0.0 { n.max(1) } else { n }
        })
    }));

    (0..height)
        .map(|row| {
            // `row` 0 is the top; its dots start at level (height - 1 - row) × 4.
            let base = (height - 1 - row) * 4;
            let shade = if height > 1 {
                rgb.lerp(theme.bg, FADE * row as f32 / (height - 1) as f32)
            } else {
                rgb
            };
            let text: String = (0..width)
                .map(|cell| {
                    let mut bits = 0u8;
                    for (side, column) in [LEFT, RIGHT].iter().enumerate() {
                        let n = dots[cell * 2 + side]
                            .unwrap_or(0)
                            .saturating_sub(base)
                            .min(4);
                        for bit in &column[..n] {
                            bits |= bit;
                        }
                    }
                    if bits == 0 {
                        ' '
                    } else {
                        char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ')
                    }
                })
                .collect();
            Line::from(Span::styled(text, Style::new().fg(color(shade))))
        })
        .collect()
}

/// A horizontal bar `ratio` (0 to 1) of `width` cells, fading from a dim shade of `rgb` to
/// the full colour at its tip, which is drawn in eighths of a cell.
pub fn bar(theme: &Theme, rgb: Rgb, ratio: f64, width: u16) -> Vec<Span<'static>> {
    const EIGHTHS: [char; 8] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let width = usize::from(width);
    let eighths = (ratio.clamp(0.0, 1.0) * width as f64 * 8.0).round() as usize;
    let full = eighths / 8;
    let mut spans = Vec::new();
    for i in 0..full {
        let t = if full > 1 {
            i as f32 / (full - 1) as f32
        } else {
            1.0
        };
        spans.push(Span::styled(
            "█",
            Style::new().fg(color(rgb.lerp(theme.bg, 0.55 * (1.0 - t)))),
        ));
    }
    let rest = eighths % 8;
    if rest > 0 && full < width {
        spans.push(Span::styled(
            EIGHTHS[rest].to_string(),
            Style::new().fg(color(rgb)),
        ));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::THEMES;

    /// The chart's characters only.
    fn text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn full_half_and_empty_columns() {
        let t = &THEMES[0];
        // Two rows = 8 steps. Samples: full, half, zero, missing.
        let lines = braille(
            t,
            t.accent,
            &[Some(1.0), Some(0.5), Some(0.0), None],
            1.0,
            2,
            2,
        );
        let rows = text(&lines);
        // Top row: only the full column has dots (left column all four = ⡇).
        assert_eq!(rows[0], "⡇ ");
        // Bottom row: full and half both fill the cell (⣿), the zero and missing are blank.
        assert_eq!(rows[1], "⣿ ");
    }

    #[test]
    fn few_samples_are_right_aligned_and_tiny_values_show() {
        let t = &THEMES[0];
        let rows = text(&braille(t, t.accent, &[Some(0.001)], 1.0, 3, 1));
        // One sample in the last cell's right column, one dot high (⢀).
        assert_eq!(rows[0], "  ⢀");
    }

    #[test]
    fn the_top_row_is_brighter_than_the_bottom() {
        let t = &THEMES[0];
        let lines = braille(t, t.accent, &[Some(1.0); 4], 1.0, 2, 3);
        assert_eq!(lines[0].spans[0].style.fg, Some(color(t.accent)));
        assert_ne!(lines[2].spans[0].style.fg, Some(color(t.accent)));
    }

    #[test]
    fn bars_have_smooth_tips_and_fit() {
        let t = &THEMES[0];
        let width = |spans: &[Span]| {
            spans
                .iter()
                .map(|s| s.content.chars().count())
                .sum::<usize>()
        };
        assert_eq!(width(&bar(t, t.accent, 1.0, 10)), 10);
        let half = bar(t, t.accent, 0.55, 10);
        assert_eq!(width(&half), 6);
        assert_eq!(half.last().unwrap().content, "▌");
        assert!(bar(t, t.accent, 0.0, 10).is_empty());
    }
}
