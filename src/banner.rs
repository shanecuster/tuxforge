//! The big "tuxforge" title at the top of the screen, plus a one-line tagline under it.
//!
//! Styled the same way as zerohour's banner (`tui/src/ui/banner.rs`): the word is drawn in
//! 3 rows of half-block characters (`▀ ▄ █`), and each column gets a colour part of the way
//! from the theme's `accent` slot (left edge) to its `banner_end` slot (right edge), so every
//! theme gets its own gradient and nothing is hard-coded. The tagline under it is muted.
//!
//! When the window is short or narrow ([`fits`] says no), the UI shows the one-line header
//! instead, with "tuxforge" in bold accent text at the start of the tab line.

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::theme::{Rgb, Theme, color};

/// The half-block wordmark. Every row is exactly 31 columns wide, the same as zerohour's.
/// The letters follow zerohour's font (`u`, `o`, `r` and `e` are identical); `t`, `x`, `f`
/// and `g` were drawn to match it.
const LETTERS: [&str; 3] = [
    "▀█▀ █ █ ▀▄▀ █▀▀ █▀█ █▀█ █▀▀ █▀▀",
    " █  █ █ ▄▀▄ █▀  █ █ █▀▄ █ █ █▀▀",
    " ▀  ▀▀▀ ▀ ▀ ▀   ▀▀▀ ▀ ▀ ▀▀▀ ▀▀▀",
];

/// The banner only shows on windows at least this many rows tall (zerohour's limit too), so
/// it never squeezes the cards on small screens.
pub const MIN_ROWS: u16 = 30;

/// Below this many columns the window counts as narrow and gets the one-line header
/// (zerohour's `NARROW_WIDTH`).
pub const MIN_COLUMNS: u16 = 60;

/// Rows the banner takes: the letters plus 1 for the tagline.
pub const HEIGHT: u16 = LETTERS.len() as u16 + 1;

/// How many columns the letters need. Every row is the same width, so the first row says.
/// (`chars().count()` counts characters, not bytes: `▀` is 3 bytes but one column.)
pub fn width() -> usize {
    LETTERS[0].chars().count()
}

/// Should the big banner show in a window of `width` x `rows` cells?
///
/// Yes when the window is at least [`MIN_ROWS`] tall and [`MIN_COLUMNS`] wide (which also
/// leaves the 31-column letters a margin on each side). Otherwise the UI falls back to the
/// one-line header.
pub fn fits(width: u16, rows: u16) -> bool {
    rows >= MIN_ROWS && width >= MIN_COLUMNS
}

/// Draws the letters and `tagline` centred in `area` (which is [`HEIGHT`] rows tall).
pub fn draw(frame: &mut Frame, area: Rect, theme: &Theme, tagline: &str) {
    let total = width();
    let mut lines: Vec<Line> = LETTERS
        .iter()
        .map(|row| {
            // One span per character, so each column can have its own colour.
            let spans: Vec<Span> = row
                .chars()
                .enumerate()
                .map(|(column, ch)| {
                    Span::styled(
                        ch.to_string(),
                        Style::new().fg(color(column_color(theme, column, total))),
                    )
                })
                .collect();
            Line::from(spans)
        })
        .collect();

    // The tagline, cut to the window width so it never wraps into the tab line.
    let tagline: String = tagline.chars().take(usize::from(area.width)).collect();
    lines.push(Line::styled(tagline, Style::new().fg(color(theme.muted))));

    // Every row has the same width, so centring each line keeps the letters lined up.
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
}

/// The gradient colour for one column of the letters: the `accent` slot at the left edge
/// (column 0), the `banner_end` slot at the right edge (column `width - 1`), evenly mixed
/// in between.
fn column_color(theme: &Theme, column: usize, width: usize) -> Rgb {
    // How far across the banner this column is: 0.0 at the left, 1.0 at the right.
    // (`width.max(2) - 1` is never 0, so this never divides by zero.)
    let t = column as f32 / (width.max(2) - 1) as f32;
    theme.accent.lerp(theme.banner_end, t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::THEMES;

    #[test]
    fn every_row_has_the_same_width() {
        for row in LETTERS {
            assert_eq!(row.chars().count(), 31, "{row:?}");
        }
        assert_eq!(width(), 31);
        assert_eq!(HEIGHT, 4);
    }

    #[test]
    fn only_whole_block_characters_and_spaces_are_used() {
        for row in LETTERS {
            assert!(row.chars().all(|c| " ▀▄█".contains(c)), "{row:?}");
        }
    }

    #[test]
    fn shows_only_on_tall_wide_windows() {
        assert!(fits(MIN_COLUMNS, MIN_ROWS));
        assert!(!fits(MIN_COLUMNS - 1, 50), "narrow");
        assert!(!fits(200, MIN_ROWS - 1), "short");
        // The letters always have a margin when the banner shows.
        assert!(usize::from(MIN_COLUMNS) >= width() + 4);
    }

    #[test]
    fn gradient_runs_from_the_accent_slot_to_the_banner_end_slot() {
        for theme in THEMES {
            assert_eq!(column_color(theme, 0, 31), theme.accent, "{}", theme.name);
            assert_eq!(
                column_color(theme, 30, 31),
                theme.banner_end,
                "{}",
                theme.name
            );
            assert_eq!(
                column_color(theme, 15, 31),
                theme.accent.lerp(theme.banner_end, 0.5)
            );
        }
    }
}
