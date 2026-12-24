//! List and summary helpers shared by the Software and Updates views: summary lines of
//! counts, lists laid out in columns with search highlights, "+ N more" lines, and the
//! braille bar-chart columns used for per-month and per-week charts.

use std::ops::Range;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::panel::{Size, card_height};
use chrono::{Local, TimeZone};

use crate::theme::{Rgb, Theme, color};
use crate::widgets::{self, Look};

/// List rows a card shows without a search (the rest are counted in a "+ N more" line).
pub(crate) const ROWS: usize = 12;

/// List rows a card shows while searching.
pub(crate) const SEARCH_ROWS: usize = 20;

/// Space between columns of a list.
pub(crate) const COLUMN_GAP: usize = 3;

/// The widest a list column gets, so long names don't make one huge column.
pub(crate) const MAX_COLUMN: usize = 46;

/// The narrowest a column gets when a list is squeezed into two columns (longer names and
/// versions are then cut with "…").
pub(crate) const MIN_COLUMN: usize = 28;

/// A muted line of text.
pub(crate) fn muted(theme: &Theme, text: impl Into<String>) -> Line<'static> {
    Line::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// Muted text that wraps between words, for messages that may not fit a narrow card.
pub(crate) fn note(theme: &Theme, text: &str, width: u16) -> Vec<Line<'static>> {
    widgets::wrap(text, usize::from(width), usize::MAX)
        .into_iter()
        .map(|line| muted(theme, line))
        .collect()
}

/// A number in bold normal text, for summary lines.
pub(crate) fn number(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new()
            .fg(color(theme.fg))
            .add_modifier(Modifier::BOLD),
    )
}

/// A word in muted text, for summary lines.
pub(crate) fn word(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// A summary line of (number, word) pairs: "2086 packages · 283 explicit · 9.1 GiB",
/// wrapped to `width`.
pub(crate) fn summary(theme: &Theme, pairs: &[(String, &str)], width: u16) -> Vec<Line<'static>> {
    let items = pairs
        .iter()
        .map(|(n, w)| {
            let mut spans = vec![number(theme, n.clone())];
            if !w.is_empty() {
                spans.push(word(theme, format!(" {w}")));
            }
            spans
        })
        .collect();
    widgets::flow(Vec::new(), items, word(theme, " · "), 0, usize::from(width))
}

/// One entry in a list: a name (perhaps with a highlighted match) and a muted detail.
pub(crate) struct Entry {
    /// The name, in the card colour.
    pub(crate) name: String,
    /// The part of `name` the search matched, as a byte range.
    pub(crate) hit: Option<Range<usize>>,
    /// Text after the name, e.g. the version.
    pub(crate) detail: String,
    /// What to show instead when `detail` doesn't fit, so its important part isn't the part
    /// that gets cut: just the new version for an update. Empty = cut `detail`.
    pub(crate) short: String,
    /// A dimmer name: installed only as a dependency.
    pub(crate) dim: bool,
}

impl Entry {
    /// Columns the entry needs: name, a space, detail.
    pub(crate) fn width(&self) -> usize {
        let detail = self.detail.chars().count();
        self.name.chars().count() + if detail > 0 { 1 + detail } else { 0 }
    }
}

/// `text` as spans in `base` style, with the `hit` range in `highlight` style.
pub(crate) fn highlighted(
    text: &str,
    hit: Option<&Range<usize>>,
    base: Style,
    highlight: Style,
) -> Vec<Span<'static>> {
    match hit {
        Some(r) if r.end <= text.len() => vec![
            Span::styled(text[..r.start].to_string(), base),
            Span::styled(text[r.clone()].to_string(), highlight),
            Span::styled(text[r.end..].to_string(), base),
        ],
        _ => vec![Span::styled(text.to_string(), base)],
    }
}

/// Lays `entries` out in columns across `width`, filling each column top to bottom
/// (so an alphabetical list reads down), using at most `max_rows` rows. Returns the lines
/// and how many entries didn't fit.
pub(crate) fn columns(
    look: Look,
    entries: &[Entry],
    width: u16,
    max_rows: usize,
) -> (Vec<Line<'static>>, usize) {
    let theme = look.theme;
    if entries.is_empty() {
        return (Vec::new(), 0);
    }
    let width = usize::from(width);
    // Every column is as wide as the widest entry (capped), so they line up.
    let column = entries
        .iter()
        .map(Entry::width)
        .max()
        .unwrap_or(1)
        .min(MAX_COLUMN)
        .min(width.max(1));
    let mut count = ((width + COLUMN_GAP) / (column + COLUMN_GAP)).max(1);
    // One long entry shouldn't leave a whole list in one column when two would fit if
    // the longest entries were cut a little.
    let mut column = column;
    if count == 1 && entries.len() > 1 && width >= 2 * MIN_COLUMN + COLUMN_GAP {
        count = 2;
        column = (width - COLUMN_GAP) / 2;
    }
    let rows = entries.len().div_ceil(count).min(max_rows);
    let shown = (rows * count).min(entries.len());

    let name_style = |dim: bool| {
        let rgb = if dim {
            look.card.lerp(theme.bg, 0.4)
        } else {
            look.card
        };
        Style::new().fg(color(rgb))
    };
    let highlight = Style::new()
        .fg(color(theme.bg))
        .bg(color(look.card))
        .add_modifier(Modifier::BOLD);
    let detail_style = Style::new().fg(color(theme.muted));

    let mut lines = Vec::new();
    for row in 0..rows {
        let mut spans = Vec::new();
        for col in 0..count {
            let Some(entry) = entries[..shown].get(col * rows + row) else {
                break;
            };
            if col > 0 {
                spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
            }
            // A name too long for the column is cut; the match highlight is then dropped
            // if it falls in the cut part.
            let name_room = column.min(entry.name.chars().count());
            let name = widgets::truncate(&entry.name, name_room);
            let hit = if name == entry.name {
                entry.hit.as_ref()
            } else {
                // The kept part is everything before the "…".
                let kept = name.len() - '…'.len_utf8();
                entry.hit.as_ref().filter(|r| r.end <= kept)
            };
            spans.extend(highlighted(&name, hit, name_style(entry.dim), highlight));
            let used = name.chars().count();
            let room = column.saturating_sub(used + 1);
            let fits = entry.detail.chars().count() <= room;
            let detail = if fits || entry.short.is_empty() {
                &entry.detail
            } else {
                &entry.short
            };
            let detail = if detail.is_empty() || room == 0 {
                String::new()
            } else {
                format!(" {}", widgets::truncate(detail, room))
            };
            let pad = column.saturating_sub(used + detail.chars().count());
            spans.push(Span::styled(detail, detail_style));
            // Pad every column but the last, so the next one starts in line.
            if col + 1 < count {
                spans.push(Span::raw(" ".repeat(pad)));
            }
        }
        lines.push(Line::from(spans));
    }
    (lines, entries.len() - shown)
}

/// The lines under a list: "+ N more", with a hint to search when not searching.
pub(crate) fn more_line(theme: &Theme, hidden: usize, searching: bool) -> Option<Line<'static>> {
    (hidden > 0).then(|| {
        let hint = if searching { "" } else { " · / to search" };
        muted(theme, format!("+ {hidden} more{hint}"))
    })
}

/// The search line for a card: "3 matches for "fire"" or "No matches for "fire"".
pub(crate) fn matches_line(look: Look, found: usize, search: &str) -> Line<'static> {
    let theme = look.theme;
    if found == 0 {
        return muted(theme, format!("No matches for \"{search}\""));
    }
    let noun = if found == 1 { "match" } else { "matches" };
    Line::from(vec![
        number(theme, found.to_string()),
        word(theme, format!(" {noun} for ")),
        Span::styled(
            format!("\"{search}\""),
            Style::new()
                .fg(color(look.card))
                .add_modifier(Modifier::BOLD),
        ),
    ])
}

/// A card's height for `lines` lines, and whether it is wide.
pub(crate) fn sized(lines: usize, wide: bool) -> Size {
    Size {
        fill: false,
        height: card_height(lines),
        wide,
    }
}

/// Adds a list to `lines`: under a match count while searching, capped, with "+ N more".
pub(crate) fn list_with_search(
    look: Look,
    lines: &mut Vec<Line<'static>>,
    entries: Vec<Entry>,
    search: &str,
    width: u16,
) {
    let searching = !search.is_empty();
    if searching {
        lines.push(matches_line(look, entries.len(), search));
    }
    let max_rows = if searching { SEARCH_ROWS } else { ROWS };
    let (list, hidden) = columns(look, &entries, width, max_rows);
    lines.extend(list);
    lines.extend(more_line(look.theme, hidden, searching));
}

/// The chart's dot columns for monthly `counts` across `width` cells: each month gets an
/// equal run of columns with a one-column gap, aligned to the right edge. Returns the
/// samples and the cell where each month starts (for its label).
pub(crate) fn month_columns(counts: &[usize], width: usize) -> (Vec<Option<f64>>, Vec<usize>) {
    let dots = width * 2;
    let per = (dots / counts.len().max(1)).max(1);
    let lead = dots.saturating_sub(per * counts.len());
    let mut samples = vec![None; lead];
    let mut starts = Vec::new();
    for &n in counts {
        starts.push(samples.len() / 2);
        let bar = if per >= 3 { per - 1 } else { per };
        samples.extend(std::iter::repeat_n(Some(n as f64), bar));
        samples.extend(std::iter::repeat_n(None, per - bar));
    }
    (samples, starts)
}

/// "Reading…" while a first read runs.
pub(crate) fn reading(theme: &Theme) -> Vec<Line<'static>> {
    vec![muted(theme, "Reading…")]
}

/// Bold text in `rgb`.
pub(crate) fn bold(rgb: Rgb, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new().fg(color(rgb)).add_modifier(Modifier::BOLD),
    )
}

/// A local time as "today 13:00", "yesterday 13:05", "Dec 21 13:05" or "Dec 21 2025".
pub(crate) fn when(secs: i64) -> String {
    let Some(t) = Local.timestamp_opt(secs, 0).single() else {
        return String::new();
    };
    let today = Local::now().date_naive();
    let days = (today - t.date_naive()).num_days();
    let time = t.format("%H:%M");
    match days {
        0 => format!("today {time}"),
        1 => format!("yesterday {time}"),
        _ if t.date_naive().format("%Y").to_string() == today.format("%Y").to_string() => {
            format!("{} {time}", t.format("%b %-d"))
        }
        _ => t.format("%b %-d %Y").to_string(),
    }
}

/// A span of seconds as "9 s", "4 min", "15 h", "6 days".
pub(crate) fn span(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        3600..172_800 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

/// A day number as "Dec 3".
pub(crate) fn day_name(day: i64) -> String {
    chrono::NaiveDate::from_ymd_opt(1970, 1, 1)
        .and_then(|e| e.checked_add_signed(chrono::Duration::days(day)))
        .map(|d| d.format("%b %-d").to_string())
        .unwrap_or_default()
}

/// A muted axis line with `left` and `right` at the two ends.
pub(crate) fn ends(theme: &Theme, left: &str, right: &str, width: u16) -> Line<'static> {
    let gap = usize::from(width).saturating_sub(left.chars().count() + right.chars().count());
    muted(theme, format!("{left}{}{right}", " ".repeat(gap)))
}
