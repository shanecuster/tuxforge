//! The footer: key hints, the search being typed, or the last message.
//!
//! The footer is a list of items separated by " · ", for example:
//! ```text
//!  o overview · h hardware · s software · u updates · i insights · t theme · r refresh ...
//! ```
//! Items are never cut. When they don't fit on one line the footer wraps to more lines,
//! breaking between the view keys and the other keys if that makes both lines fit, and
//! otherwise filling each line as far as it goes ([`wrap`]). "↓ more (j/k)" is an item like
//! the others, so it wraps too and can never cover a hint.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Mode};
use crate::theme::{Theme, color};
use crate::view::View;

/// The space before the first item on each line.
const LEAD: usize = 1;

/// What goes between two items on a line.
const SEPARATOR: &str = " · ";

/// What an item is, which sets its colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A key hint: the key in the accent colour, what it does in muted text.
    Hint,
    /// The search being typed or kept, in the accent colour.
    Search,
    /// A message ("Theme: Nord"), in normal text.
    Status,
    /// "↓ more (j/k)", in bold accent: it's a hint, not a warning, so it keeps out of the
    /// green/yellow/red that mean health and load.
    More,
}

/// One footer item.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    /// The key part of a hint ("o", "/"); empty for other kinds.
    key: String,
    /// The words.
    text: String,
    /// How it is coloured.
    kind: Kind,
}

impl Item {
    /// A key hint, e.g. `hint('o', "overview")`.
    fn hint(key: &str, text: &str) -> Item {
        Item {
            key: key.into(),
            text: text.into(),
            kind: Kind::Hint,
        }
    }

    /// A plain item of the given kind.
    fn plain(kind: Kind, text: String) -> Item {
        Item {
            key: String::new(),
            text,
            kind,
        }
    }

    /// Columns the item takes ("o overview" = 10).
    fn width(&self) -> usize {
        let gap = usize::from(!self.key.is_empty() && !self.text.is_empty());
        self.key.chars().count() + gap + self.text.chars().count()
    }

    /// The item as coloured spans.
    fn spans(&self, theme: &Theme) -> Vec<Span<'static>> {
        let style = |c| Style::new().fg(color(c));
        match self.kind {
            Kind::Hint => vec![
                Span::styled(self.key.clone(), style(theme.accent)),
                Span::styled(format!(" {}", self.text), style(theme.muted)),
            ],
            Kind::Search => vec![Span::styled(self.text.clone(), style(theme.accent))],
            Kind::Status => vec![Span::styled(self.text.clone(), style(theme.fg))],
            Kind::More => vec![Span::styled(
                self.text.clone(),
                style(theme.accent).add_modifier(ratatui::style::Modifier::BOLD),
            )],
        }
    }
}

/// The key hints, plus the kept search and "↓ more" when they apply. Returns the items and
/// where the view keys end (the preferred place to break onto a second line).
fn hint_items(app: &App, more_below: bool) -> (Vec<Item>, usize) {
    let mut items: Vec<Item> = View::ALL
        .iter()
        .map(|v| Item::hint(&v.key().to_string(), &v.title().to_lowercase()))
        .collect();
    let views_end = items.len();
    for (key, text) in [
        ("t", "theme"),
        ("r", "refresh"),
        ("/", "search"),
        ("x", "screenshot"),
        ("q", "quit"),
    ] {
        items.push(Item::hint(key, text));
    }
    // The Commands view's own key: full lines or names only.
    if app.view == View::Commands {
        let text = if app.show_full_lines() {
            "names only"
        } else {
            "full lines"
        };
        items.push(Item::hint("f", text));
    }
    if !app.search.is_empty() {
        items.push(Item::plain(Kind::Search, format!("search: {}", app.search)));
    }
    if more_below {
        items.push(more_item());
    }
    (items, views_end)
}

/// The "↓ more" item.
fn more_item() -> Item {
    Item::plain(Kind::More, "↓ more (j/k)".into())
}

/// The items for whatever the footer is showing now, and the preferred break (if any).
fn items(app: &App, more_below: bool) -> (Vec<Item>, Option<usize>) {
    let mut items = if app.mode == Mode::Search {
        // A bar after the text stands in for a cursor.
        vec![
            Item::plain(Kind::Search, format!("/{}▏", app.search)),
            Item::hint("Enter", "keep"),
            Item::hint("Esc", "clear"),
        ]
    } else if let Some(status) = &app.status {
        vec![Item::plain(Kind::Status, status.clone())]
    } else {
        let (items, views_end) = hint_items(app, more_below);
        return (items, Some(views_end));
    };
    if more_below {
        items.push(more_item());
    }
    (items, None)
}

/// How many lines the footer needs at `width` columns.
///
/// It's at least as tall as the key hints need, even while a message or the search line is
/// showing, so the cards don't jump up and down as messages come and go.
pub fn height(app: &App, width: u16, more_below: bool) -> u16 {
    let lines = |(items, prefer): (Vec<Item>, Option<usize>)| {
        let widths: Vec<usize> = items.iter().map(Item::width).collect();
        wrap(&widths, prefer, usize::from(width)).len()
    };
    let (hints, views_end) = hint_items(app, more_below);
    let needed = lines((hints, Some(views_end))).max(lines(items(app, more_below)));
    u16::try_from(needed).unwrap_or(u16::MAX)
}

/// Draws the footer into `area` (which is [`height`] lines tall).
pub fn draw(frame: &mut Frame, area: Rect, app: &App, more_below: bool) {
    let theme = app.theme;
    let (items, prefer) = items(app, more_below);
    let widths: Vec<usize> = items.iter().map(Item::width).collect();
    let separator = Style::new().fg(color(theme.muted));

    let lines: Vec<Line> = wrap(&widths, prefer, usize::from(area.width))
        .into_iter()
        .map(|range| {
            let mut spans = vec![Span::raw(" ".repeat(LEAD))];
            for (n, item) in items[range].iter().enumerate() {
                if n > 0 {
                    spans.push(Span::styled(SEPARATOR, separator));
                }
                spans.extend(item.spans(theme));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// Splits items of the given `widths` into lines of at most `width` columns, as ranges of
/// item indexes. Lines start with [`LEAD`] and put [`SEPARATOR`] between items.
///
/// 1. Everything on one line, if it fits.
/// 2. Otherwise, break at `prefer` (between the view keys and the rest), if both halves fit.
/// 3. Otherwise, fill each line greedily. An item wider than a whole line gets a line to
///    itself (the terminal is then simply too narrow for it).
pub fn wrap(widths: &[usize], prefer: Option<usize>, width: usize) -> Vec<std::ops::Range<usize>> {
    // Columns a line holding the items `range` takes.
    let line_width = |range: std::ops::Range<usize>| {
        let count = range.len();
        LEAD + widths[range].iter().sum::<usize>()
            + SEPARATOR.chars().count() * count.saturating_sub(1)
    };
    let all = 0..widths.len();
    if widths.is_empty() || line_width(all.clone()) <= width {
        return vec![all];
    }
    if let Some(at) = prefer.filter(|&at| at > 0 && at < widths.len())
        && line_width(0..at) <= width
        && line_width(at..widths.len()) <= width
    {
        return vec![0..at, at..widths.len()];
    }
    let mut lines = Vec::new();
    let mut start = 0;
    for end in 1..=widths.len() {
        // Close the line before item `end - 1` if adding it would overflow.
        if end - 1 > start && line_width(start..end) > width {
            lines.push(start..end - 1);
            start = end - 1;
        }
    }
    lines.push(start..widths.len());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// An app that never touches the real config file.
    fn app() -> App {
        App::new(
            Config::default(),
            std::env::temp_dir().join("tuxforge-footer-test/unused.conf"),
        )
    }

    /// The footer's text at `width` columns, one string per line.
    fn lines(app: &App, width: usize, more: bool) -> Vec<String> {
        let (items, prefer) = items(app, more);
        let widths: Vec<usize> = items.iter().map(Item::width).collect();
        wrap(&widths, prefer, width)
            .into_iter()
            .map(|r| {
                let words: Vec<String> = items[r]
                    .iter()
                    .map(|i| {
                        if i.key.is_empty() {
                            i.text.clone()
                        } else {
                            format!("{} {}", i.key, i.text)
                        }
                    })
                    .collect();
                format!(" {}", words.join(SEPARATOR))
            })
            .collect()
    }

    #[test]
    fn view_keys_are_labelled() {
        let text = lines(&app(), 500, false).join("\n");
        for label in [
            "o overview",
            "h hardware",
            "s software",
            "u updates",
            "i insights",
            "t theme",
            "r refresh",
            "/ search",
            "x screenshot",
            "q quit",
        ] {
            assert!(text.contains(label), "{label}");
        }
    }

    #[test]
    fn wide_windows_use_one_line() {
        assert_eq!(lines(&app(), 200, true).len(), 1);
    }

    #[test]
    fn medium_windows_break_between_view_keys_and_the_rest() {
        let out = lines(&app(), 80, false);
        assert_eq!(out.len(), 2);
        assert!(out[0].ends_with("c commands"), "{out:?}");
        assert!(out[1].starts_with(" t theme"), "{out:?}");
    }

    #[test]
    fn nothing_is_cut_and_more_never_overlaps() {
        let app = app();
        for width in 30..200 {
            let out = lines(&app, width, true);
            for line in &out {
                assert!(line.chars().count() <= width, "{width}: {line:?}");
            }
            // Every item appears whole, including "↓ more".
            let joined = out.join(" · ");
            assert!(joined.contains("↓ more (j/k)"), "{width}");
            assert!(joined.contains("x screenshot"), "{width}");
        }
    }

    #[test]
    fn greedy_wrap_fills_lines_in_order() {
        // Lead 1 + "aaaa" + " · " + "bbbb" = 12; adding " · cccc" would make 19.
        assert_eq!(wrap(&[4, 4, 4], None, 12), vec![0..2, 2..3]);
        // An item wider than the line gets a line to itself rather than an empty line.
        assert_eq!(wrap(&[20, 2], None, 10), vec![0..1, 1..2]);
        assert_eq!(wrap(&[], None, 10), vec![0..0]);
    }

    #[test]
    fn height_follows_the_hints_even_while_a_message_shows() {
        let mut app = app();
        let hints = height(&app, 70, false);
        app.status = Some("Theme: Nord".into());
        assert_eq!(height(&app, 70, false), hints);
        assert_eq!(height(&app, 200, false), 1);
    }
}
