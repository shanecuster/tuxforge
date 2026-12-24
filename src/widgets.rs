//! Small drawing helpers shared by panels: colour-coded gauges and label/value rows.
//!
//! **Colour rules.** Each card has its own colour ([`Look::card`]): its labels, device
//! names and the start of its bar gradients use it, so every card is recognisable at a
//! glance. Green, yellow and red (the theme's `ok`, `warn` and `danger`) only ever mean
//! health or load: a bar's gradient runs from the card colour into the load colour at its
//! tip, and the percentage is printed in the load colour.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::theme::{Rgb, THEMES, Theme, color};

/// What a card is painted with: the theme, and the card's own colour from it.
#[derive(Debug, Clone, Copy)]
pub struct Look<'a> {
    /// The current theme.
    pub theme: &'a Theme,
    /// This card's colour (see [`crate::theme::Card`]).
    pub card: Rgb,
}

impl Look<'static> {
    /// A stand-in look for measuring (a panel working out its height): colours don't
    /// change sizes, so any theme will do.
    pub fn for_measuring() -> Look<'static> {
        Look {
            theme: &THEMES[0],
            card: THEMES[0].cards[0],
        }
    }
}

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

/// The start of the heat scale: the card colour, darkened partway toward the background.
fn heat_idle(look: Look) -> Rgb {
    look.card.lerp(look.theme.bg, 0.55)
}

/// A heatmap colour for a load from 0.0 to 1.0. Idle and light load stay in the card's own
/// colour (a dim tint brightening to the full colour at 25 %), so a quiet CPU still reads
/// as the CPU card's colour; from there it runs through `ok` (55 %) and `warn` to `danger`
/// (flat out), so busy cores stand out in the status colours.
pub fn heat_color(look: Look, load: f64) -> Rgb {
    let theme = look.theme;
    let load = load.clamp(0.0, 1.0) as f32;
    if load < 0.25 {
        heat_idle(look).lerp(look.card, load / 0.25)
    } else if load < 0.55 {
        look.card.lerp(theme.ok, (load - 0.25) / 0.30)
    } else if load < 0.80 {
        theme.ok.lerp(theme.warn, (load - 0.55) / 0.25)
    } else {
        theme.warn.lerp(theme.danger, (load - 0.80) / 0.20)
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
    look: Look,
    columns: GaugeColumns,
    label: &str,
    ratio: Option<f64>,
    detail: &str,
    width: u16,
) -> Line<'static> {
    // A row whose detail is empty still keeps the detail column (as blank space) when the
    // group has one, so its bar lines up with its neighbours'.
    let show_detail = columns.detail > 0 && gauge_fits_detail(columns, width);
    let theme = look.theme;
    let width = usize::from(width);
    let label_width = columns.label;
    let label = Span::styled(
        format!("{:<label_width$} ", truncate(label, label_width)),
        Style::new()
            .fg(color(look.card))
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

    // The filled part is a gradient from the card colour into the load colour at its tip,
    // one cell at a time; the rest is a faint track in the card colour.
    let filled = ((ratio * bar_width as f64).round() as usize).min(bar_width);
    let level_rgb = level_color(theme, ratio);
    let level = color(level_rgb);
    let mut spans = vec![label];
    for i in 0..filled {
        let t = if filled <= 1 {
            1.0
        } else {
            i as f32 / (filled - 1) as f32
        };
        spans.push(Span::styled(
            "█",
            Style::new().fg(color(look.card.lerp(level_rgb, t))),
        ));
    }
    spans.extend([
        Span::styled(
            "░".repeat(bar_width - filled),
            Style::new().fg(color(look.card.lerp(theme.bg, 0.45))),
        ),
        Span::styled(
            format!(" {:>3.0}%", ratio * 100.0),
            Style::new().fg(level).add_modifier(Modifier::BOLD),
        ),
    ]);
    if show_detail {
        spans.push(Span::styled(
            format!("  {detail:>detail_width$}"),
            Style::new().fg(color(theme.muted)),
        ));
    }
    Line::from(spans)
}

/// A [`fact`] whose value wraps between words when it is wider than the row, lined up under
/// itself.
pub fn fact_lines(
    look: Look,
    label: &str,
    label_width: usize,
    value: Option<&str>,
    width: u16,
) -> Vec<Line<'static>> {
    let room = usize::from(width).saturating_sub(label_width + 2);
    let Some(value) = value.filter(|v| v.chars().count() > room) else {
        return vec![fact(look, label, label_width, value)];
    };
    wrap(value, room, usize::MAX)
        .iter()
        .enumerate()
        .map(|(i, part)| {
            fact(
                look,
                if i == 0 { label } else { "" },
                label_width,
                Some(part),
            )
        })
        .collect()
}

/// The shortest bar drawn beside a name (see [`bar_name_width`]).
const MIN_NAMED_BAR: usize = 3;

/// The name column's width in a list of "name bar value" rows `width` columns wide: the
/// whole of the `longest` name, as long as the value and a short bar still fit.
pub fn bar_name_width(longest: usize, value: usize, width: u16) -> usize {
    longest.min(usize::from(width).saturating_sub(value + 2 + MIN_NAMED_BAR))
}

/// The command that saves a root-only `listing` to a file (`redirect`), ready to copy, in
/// the card's colour. `mkdir` adds a line that makes the cache folder first.
///
/// When it doesn't fit on one line it splits before the `>` with a shell line continuation
/// (`\`), so it still pastes as one command. It is indented by two columns, or by fewer
/// where that would cut its end off.
pub fn save_command(
    look: Look,
    mkdir: bool,
    listing: &str,
    redirect: &str,
    width: u16,
) -> Vec<Line<'static>> {
    let width = usize::from(width);
    let mut commands = Vec::new();
    if mkdir {
        commands.push("mkdir -p ~/.cache/tuxforge".to_string());
    }
    let whole = format!("{listing} {redirect}");
    if whole.len() <= width {
        commands.push(whole);
    } else {
        commands.push(format!("{listing} \\"));
        commands.push(redirect.to_string());
    }
    let longest = commands.iter().map(String::len).max().unwrap_or(0);
    let indent = " ".repeat(width.saturating_sub(longest).min(2));
    commands
        .into_iter()
        .map(|c| Line::styled(format!("{indent}{c}"), Style::new().fg(color(look.card))))
        .collect()
}

/// A "label  value" row: the label bold in the card's colour, padded to `label_width`, then
/// the value in normal text. A missing value reads "not available" in muted text.
pub fn fact(look: Look, label: &str, label_width: usize, value: Option<&str>) -> Line<'static> {
    let theme = look.theme;
    let label = Span::styled(
        format!("{label:<label_width$}  "),
        Style::new()
            .fg(color(look.card))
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

/// `text` split between words into lines of at most `width` characters. A word longer than a
/// line is split. Past `max_lines` lines the rest is dropped, and the last line ends in "…".
pub fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while !word.is_empty() {
            let line = lines.last_mut().expect("starts with one line");
            let used = line.chars().count();
            let gap = usize::from(used > 0);
            if used + gap + word.len() <= width {
                if gap > 0 {
                    line.push(' ');
                }
                line.extend(word.drain(..));
            } else if used > 0 {
                lines.push(String::new());
            } else {
                line.extend(word.drain(..width));
                lines.push(String::new());
            }
        }
    }
    // Splitting a word that ends exactly at the edge leaves an empty line behind.
    if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            let kept: String = last.chars().take(width - 1).collect();
            *last = format!("{}…", kept.trim_end());
        }
    }
    lines
}

/// `path` shortened to `max` characters by leaving out folders from the middle, so the file
/// name always shows whole: "/etc/tpm2-tss/fapi-profiles/x.json" becomes "/etc/…/x.json".
/// `None` when even "…/x.json" doesn't fit.
pub fn short_path(path: &str, max: usize) -> Option<String> {
    if path.chars().count() <= max {
        return Some(path.to_string());
    }
    let (folder, file) = path.rsplit_once('/')?;
    let folders: Vec<&str> = folder.split('/').collect();
    (0..folders.len())
        .rev()
        .map(|kept| {
            let lead: String = folders[..kept].iter().map(|f| format!("{f}/")).collect();
            // A lone leading "/" would read as a file in the root folder.
            let lead = if lead == "/" { "" } else { lead.as_str() };
            format!("{lead}…/{file}")
        })
        .find(|p| p.chars().count() <= max)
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

    /// A look with the theme's first card colour.
    fn look(t: &Theme) -> Look<'_> {
        Look {
            theme: t,
            card: t.cards[0],
        }
    }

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
            let line = gauge(look(t), cols, "RAM", Some(0.5), detail, width);
            let s = text(&line);
            assert_eq!(s.chars().count(), usize::from(width), "{width}: {s:?}");
            assert!(s.contains(" 50%"));
        }
    }

    #[test]
    fn narrow_gauges_drop_the_detail_first() {
        let t = &THEMES[0];
        let cols = GaugeColumns::fit([("CPU", "32 threads")], 16);
        let wide = text(&gauge(look(t), cols, "CPU", Some(0.25), "32 threads", 60));
        assert!(wide.contains("32 threads"));
        let narrow = text(&gauge(look(t), cols, "CPU", Some(0.25), "32 threads", 24));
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
                text(&gauge(look(t), cols, l, Some(0.3), d, 70))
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
        assert!(text(&gauge(look(t), cols, "CPU", None, "", 40)).contains("not available"));
        assert!(text(&fact(look(t), "Desktop", 7, None)).contains("not available"));
    }

    #[test]
    fn heat_runs_from_the_card_colour_to_the_load_colours() {
        let t = &THEMES[0];
        let l = look(t);
        assert_eq!(heat_color(l, 0.0), t.cards[0].lerp(t.bg, 0.55));
        assert_eq!(heat_color(l, 0.25), t.cards[0]);
        assert_eq!(heat_color(l, 0.55), t.ok);
        assert_eq!(heat_color(l, 1.0), t.danger);
    }

    #[test]
    fn bars_run_from_the_card_colour_to_the_load_colour() {
        let t = &THEMES[0];
        let cols = GaugeColumns::fit([("RAM", "")], 8);
        let line = gauge(look(t), cols, "RAM", Some(0.95), "", 30);
        // Spans: label, then one per filled cell, track, percentage.
        let first = line.spans[1].style.fg;
        let last_cell = line.spans[line.spans.len() - 3].style.fg;
        assert_eq!(first, Some(color(t.cards[0])));
        assert_eq!(last_cell, Some(color(t.danger)));
        // The percentage carries the load colour.
        assert_eq!(line.spans.last().unwrap().style.fg, Some(color(t.danger)));
    }

    #[test]
    fn readable_text_on_every_heat_colour() {
        for t in THEMES {
            for load in [0.0, 0.3, 0.6, 0.9, 1.0] {
                let bg = heat_color(look(t), load);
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
    fn wrap_keeps_every_word_until_the_line_limit() {
        assert_eq!(wrap("pacman -S one two", 10, 9), ["pacman -S", "one two"]);
        assert_eq!(wrap("abcdefgh ij", 4, 9), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("", 10, 9), [""]);
        assert_eq!(wrap("aa bb cc dd", 5, 1), ["aa b…"]);
        for width in 1..20 {
            for line in wrap("sudo pacman -Syu some-long-package-name", width, 3) {
                assert!(line.chars().count() <= width, "{width}: {line:?}");
            }
        }
    }

    #[test]
    fn short_paths_keep_the_file_name() {
        let path = "/etc/tpm2-tss/fapi/x.json.pacnew";
        assert_eq!(short_path(path, 40).as_deref(), Some(path));
        assert_eq!(
            short_path(path, 31).as_deref(),
            Some("/etc/tpm2-tss/…/x.json.pacnew")
        );
        assert_eq!(
            short_path(path, 25).as_deref(),
            Some("/etc/…/x.json.pacnew")
        );
        assert_eq!(short_path(path, 16).as_deref(), Some("…/x.json.pacnew"));
        assert_eq!(short_path(path, 10), None);
    }

    #[test]
    fn a_long_fact_wraps_under_its_value() {
        let lines = fact_lines(
            look(&THEMES[0]),
            "CPU",
            6,
            Some("AMD Ryzen 9 (32 threads)"),
            24,
        );
        let text: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(text, ["CPU     AMD Ryzen 9 (32", "        threads)"]);
    }

    #[test]
    fn truncate_marks_cut_text() {
        assert_eq!(truncate("/home", 10), "/home");
        assert_eq!(truncate("/run/media/long", 6), "/run/…");
        assert_eq!(truncate("abc", 0), "");
    }
}
