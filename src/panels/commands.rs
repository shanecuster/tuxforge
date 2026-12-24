//! The Commands view's panels: Recent history, Top commands, Top subcommands, Alias
//! suggestions, New this week, and Shell activity (a fill card with activity per day and
//! busiest hours).
//!
//! **Names only by default.** Every card draws from [`commands::Stats`], which holds
//! command names, a few known tools' subcommand names, counts and times, never full lines.
//! `f` reveals full lines in Recent history: only then are they read (in the background),
//! they are kept in memory only, and they are dropped as soon as `f` is pressed again,
//! screenshot mode turns on, or you leave the view. Nothing from the history is written
//! anywhere.
//!
//! Statistics are read on the first visit and on `r`; while the view is open, the history
//! files are checked every 30 seconds and re-read only if they changed (a command was run
//! in another terminal).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::commands::{self, Entry, Stats};
use crate::panel::{Ctx, Panel, Size, card_width};
use crate::sw;
use crate::theme::{Card, color};
use crate::widgets::{self, Look};

use super::lists::*;

/// How often the history files are checked for changes; the statistics (and full lines,
/// while shown) are re-read only when they did change.
const EVERY: Duration = Duration::from_secs(30);

/// How many full lines are read when they're revealed.
const FULL_LINES: usize = 2000;

/// How many rows the ranked bar cards show.
const TOP: usize = 10;

/// Width of the time column in Recent history ("yesterday 13:05").
const TIME_WIDTH: usize = 15;

/// The background read of full lines.
type LinesTask = Task<Arc<Vec<Entry>>>;

/// The shared loader: statistics always, full lines only while revealed.
#[derive(Clone, Default)]
pub struct Loader {
    /// Names-only statistics.
    stats: Task<Arc<Stats>>,
    /// Full lines, newest first. `Some` only while they're revealed; dropping it drops
    /// the only copy of the lines.
    lines: Rc<RefCell<Option<LinesTask>>>,
    /// When the history files had last changed at the last read.
    read_at: Rc<Cell<Option<std::time::SystemTime>>>,
}

impl Loader {
    /// A loader that hasn't read anything yet.
    pub fn new() -> Loader {
        Loader::default()
    }

    /// Reads the statistics (and the lines, if shown) and waits briefly for them.
    fn refresh(&self) {
        self.read_fresh(commands::history_changed());
        self.stats.wait_briefly(Duration::from_millis(400));
    }

    /// Every [`EVERY`], re-reads the history if it changed (a command was run somewhere).
    /// Otherwise the only cost is one `stat` per history file.
    fn tick(&self) {
        if !self.stats.age().is_some_and(|a| a >= EVERY) {
            return;
        }
        let changed = commands::history_changed();
        if changed != self.read_at.get() {
            self.read_fresh(changed);
        }
    }

    /// Starts reading the statistics (and the full lines, while shown), noting that the
    /// history had last changed at `changed`.
    fn read_fresh(&self, changed: Option<std::time::SystemTime>) {
        self.read_at.set(changed);
        self.stats
            .start(|| Arc::new(commands::stats().unwrap_or_default()));
        if let Some(lines) = self.lines.borrow().as_ref() {
            lines.start(|| Arc::new(commands::full_lines(FULL_LINES)));
        }
    }

    /// Full lines were turned on (read them) or off (drop them).
    fn reveal(&self, on: bool) {
        let mut lines = self.lines.borrow_mut();
        match (on, lines.is_some()) {
            (true, false) => {
                let task = Task::new();
                task.start(|| Arc::new(commands::full_lines(FULL_LINES)));
                task.wait_briefly(Duration::from_millis(200));
                *lines = Some(task);
            }
            (false, true) => *lines = None,
            _ => {}
        }
    }

    /// The statistics, once read. `None` also while the first read runs.
    fn stats(&self) -> Option<Arc<Stats>> {
        self.stats.value()
    }

    /// The full lines, while revealed and read.
    fn lines(&self) -> Option<Arc<Vec<Entry>>> {
        self.lines.borrow().as_ref().and_then(Task::value)
    }
}

/// What a card shows before the statistics are read, or when there's no history.
fn no_stats(look: Look, loader: &Loader, width: u16) -> Vec<Line<'static>> {
    if loader.stats.running_for().is_some() {
        reading(look.theme)
    } else {
        note(look.theme, "not available: no fish or bash history", width)
    }
}

/// The statistics, if there are any commands in them.
fn stats_of(loader: &Loader) -> Option<Arc<Stats>> {
    loader.stats().filter(|s| s.total > 0)
}

// ---------------------------------------------------------------------------------------
// Recent history.
// ---------------------------------------------------------------------------------------

/// The latest history entries, newest first, searchable: command names by default, full
/// lines after `f`.
pub struct HistoryPanel {
    /// The shared loader.
    loader: Loader,
}

impl HistoryPanel {
    /// A recent-history panel over `loader`.
    pub fn new(loader: Loader) -> HistoryPanel {
        HistoryPanel { loader }
    }

    /// The panel's text at `width` columns. `full` shows full lines (already false in
    /// screenshot mode).
    fn lines(&self, look: Look, search: &str, width: u16, full: bool) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(stats) = stats_of(&self.loader) else {
            return no_stats(look, &self.loader, width);
        };
        let searching = !search.is_empty();
        let max_rows = if searching { SEARCH_ROWS } else { ROWS };
        let highlight = Style::new()
            .fg(color(theme.bg))
            .bg(color(look.card))
            .add_modifier(Modifier::BOLD);
        let time = |when: Option<i64>| {
            let text = when.map(lists_when).unwrap_or_default();
            word(theme, format!("{text:<TIME_WIDTH$} "))
        };
        let room = usize::from(width).saturating_sub(TIME_WIDTH + 1);
        let mut rows: Vec<Line<'static>> = Vec::new();
        let found;

        let mut lines = vec![muted(
            theme,
            if full {
                "Full lines, in memory only · f shows names only"
            } else {
                "Command names only · f shows full lines"
            },
        )];
        if full {
            let Some(entries) = self.loader.lines() else {
                lines.push(muted(theme, "Reading…"));
                return lines;
            };
            let matching: Vec<&Entry> = entries
                .iter()
                .filter(|e| !searching || sw::find(&e.line, search).is_some())
                .collect();
            found = matching.len();
            for e in matching.iter().take(max_rows) {
                let text = widgets::truncate(&e.line, room);
                let hit = sw::find(&text, search);
                let mut spans = vec![time(e.when)];
                spans.extend(highlighted(
                    &text,
                    hit.as_ref(),
                    Style::new().fg(color(theme.fg)),
                    highlight,
                ));
                rows.push(Line::from(spans));
            }
        } else {
            let matching: Vec<_> = stats
                .recent
                .iter()
                .filter(|r| !searching || r.names.iter().any(|n| sw::find(n, search).is_some()))
                .collect();
            found = matching.len();
            for r in matching.iter().take(max_rows) {
                // Names in the card colour, joined by a muted "|", cut to the room left.
                let mut spans = vec![time(r.when)];
                let mut used = 0;
                for (i, name) in r.names.iter().enumerate() {
                    let sep = if i > 0 { 3 } else { 0 };
                    if used + sep + name.chars().count() > room {
                        spans.push(word(theme, " …"));
                        break;
                    }
                    if i > 0 {
                        spans.push(word(theme, " | "));
                    }
                    let hit = sw::find(name, search);
                    spans.extend(highlighted(
                        name,
                        hit.as_ref(),
                        Style::new().fg(color(look.card)),
                        highlight,
                    ));
                    used += sep + name.chars().count();
                }
                rows.push(Line::from(spans));
            }
        }
        if searching {
            lines.push(matches_line(look, found, search));
        }
        let hidden = found.saturating_sub(rows.len());
        lines.extend(rows);
        lines.extend(more_line(theme, hidden, searching));
        lines
    }
}

/// A time for the history column ("today 13:05").
fn lists_when(secs: i64) -> String {
    when(secs)
}

impl Panel for HistoryPanel {
    fn title(&self) -> &str {
        "Recent history"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::History)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        // Measured as names only; full lines take exactly the same number of rows.
        let lines = self.lines(Look::for_measuring(), search, card_width(available), false);
        sized(lines.len(), true)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
    }

    fn tick(&mut self) {
        self.loader.tick();
    }

    fn reveal(&mut self, on: bool) {
        self.loader.reveal(on);
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width, ctx.full_lines);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Top commands and top subcommands.
// ---------------------------------------------------------------------------------------

/// Ranked bars: "git  ████▌  901  21%" for the top `TOP` of `items` matching `search`,
/// with shares of `total`.
fn ranked_bars(
    look: Look,
    items: &[(String, usize)],
    total: usize,
    search: &str,
    width: u16,
) -> Vec<Line<'static>> {
    let theme = look.theme;
    let top: Vec<&(String, usize)> = items
        .iter()
        .filter(|(n, _)| search.is_empty() || sw::find(n, search).is_some())
        .take(TOP)
        .collect();
    if top.is_empty() {
        return vec![matches_line(look, 0, search)];
    }
    let most = top[0].1.max(1) as f64;
    let longest = top.iter().map(|(n, _)| n.chars().count()).max();
    let count_width = top[0].1.to_string().len();
    let name_width = widgets::bar_name_width(longest.unwrap_or(0), count_width + 5, width);
    // Name, a space, the bar, a space, the count, the share (" 21%").
    let bar_width = usize::from(width).saturating_sub(name_width + count_width + 7);
    let highlight = Style::new()
        .fg(color(theme.bg))
        .bg(color(look.card))
        .add_modifier(Modifier::BOLD);
    top.into_iter()
        .map(|(name, n)| {
            let shown = widgets::truncate(name, name_width);
            let hit = sw::find(&shown, search);
            let mut spans = highlighted(
                &format!("{shown:<name_width$}"),
                hit.as_ref(),
                Style::new().fg(color(look.card)),
                highlight,
            );
            spans.push(Span::raw(" "));
            let bar = crate::graph::bar(theme, look.card, *n as f64 / most, bar_width as u16);
            let drawn: usize = bar.iter().map(Span::width).sum();
            spans.extend(bar);
            spans.push(Span::raw(" ".repeat(bar_width - drawn + 1)));
            spans.push(number(theme, format!("{n:>count_width$}")));
            let share = *n as f64 * 100.0 / total.max(1) as f64;
            spans.push(word(theme, format!(" {share:>3.0}%")));
            Line::from(spans)
        })
        .collect()
}

/// The most used commands as bars, with counts and shares.
pub struct TopPanel {
    /// The shared loader.
    loader: Loader,
}

impl TopPanel {
    /// A top-commands panel over `loader`.
    pub fn new(loader: Loader) -> TopPanel {
        TopPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let Some(s) = stats_of(&self.loader) else {
            return no_stats(look, &self.loader, width);
        };
        let mut lines = summary(
            look.theme,
            &[
                (s.total.to_string(), "commands"),
                (s.top.len().to_string(), "different"),
                (s.sources.join(" + "), "history"),
            ],
            width,
        );
        lines.extend(ranked_bars(look, &s.top, s.total, search, width));
        lines
    }
}

impl Panel for TopPanel {
    fn title(&self) -> &str {
        "Top commands"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Commands)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// The most used subcommands of tools like git and cargo ("git status").
pub struct SubcommandsPanel {
    /// The shared loader.
    loader: Loader,
}

impl SubcommandsPanel {
    /// A top-subcommands panel over `loader`.
    pub fn new(loader: Loader) -> SubcommandsPanel {
        SubcommandsPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let Some(s) = stats_of(&self.loader) else {
            return no_stats(look, &self.loader, width);
        };
        if s.subcommands.is_empty() {
            return note(
                look.theme,
                "No git, cargo, systemctl... subcommands yet",
                width,
            );
        }
        let total: usize = s.subcommands.iter().map(|(_, n)| n).sum();
        let mut lines = summary(
            look.theme,
            &[
                (total.to_string(), "subcommands"),
                (s.subcommands.len().to_string(), "different"),
            ],
            width,
        );
        lines.extend(ranked_bars(look, &s.subcommands, total, search, width));
        lines
    }
}

impl Panel for SubcommandsPanel {
    fn title(&self) -> &str {
        "Top subcommands"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Subcommands)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Alias suggestions.
// ---------------------------------------------------------------------------------------

/// Short aliases for what you type most, ranked by keystrokes saved.
pub struct AliasPanel {
    /// The shared loader.
    loader: Loader,
}

impl AliasPanel {
    /// An alias-suggestions panel over `loader`.
    pub fn new(loader: Loader) -> AliasPanel {
        AliasPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(s) = stats_of(&self.loader) else {
            return no_stats(look, &self.loader, width);
        };
        let shown: Vec<_> = s
            .suggestions
            .iter()
            .filter(|g| {
                search.is_empty()
                    || sw::find(&g.alias, search).is_some()
                    || sw::find(&g.expands, search).is_some()
            })
            .collect();
        if s.suggestions.is_empty() {
            return note(theme, "Nothing typed often enough to need an alias", width);
        }
        if shown.is_empty() {
            return vec![matches_line(look, 0, search)];
        }
        let alias_width = shown.iter().map(|g| g.alias.len()).max().unwrap_or(0);
        let expand_width = shown
            .iter()
            .map(|g| g.expands.chars().count())
            .max()
            .unwrap_or(0);
        let uses_width = shown
            .iter()
            .map(|g| g.uses.to_string().len())
            .max()
            .unwrap_or(0);
        let keys_width = shown.iter().map(|g| keys(g.saves).len()).max().unwrap_or(0);
        // The fullest wording that fits every row: "112× · saves 1.0k keys", then without
        // "saves", then only how often it's typed.
        let named = alias_width + 3 + expand_width + 2 + uses_width + 1;
        let width_left = usize::from(width).saturating_sub(named);
        let joiner = [" · saves ", " · "]
            .into_iter()
            .find(|j| j.chars().count() + keys_width <= width_left);
        let mut lines = Vec::new();
        for g in &shown {
            let mut spans = vec![
                bold(look.card, format!("{:<alias_width$}", g.alias)),
                word(theme, " → "),
                Span::styled(
                    format!("{:<expand_width$}", g.expands),
                    Style::new().fg(color(theme.fg)),
                ),
                word(theme, format!("  {:>uses_width$}×", g.uses)),
            ];
            if let Some(joiner) = joiner {
                spans.push(word(theme, joiner));
                spans.push(number(theme, keys(g.saves)));
            }
            lines.push(Line::from(spans));
        }
        // How to add the top one, in fish's syntax (abbreviations show the full command
        // in history, so the counts stay right).
        let first = &shown[0];
        lines.push(Line::default());
        lines.push(muted(
            theme,
            widgets::truncate(
                &format!("fish: abbr -a {} '{}'", first.alias, first.expands),
                usize::from(width),
            ),
        ));
        lines
    }
}

/// A keystroke count as "960 keys" or "2.2k keys".
fn keys(n: usize) -> String {
    if n >= 1000 {
        format!("{:.1}k keys", n as f64 / 1000.0)
    } else {
        format!("{n} keys")
    }
}

impl Panel for AliasPanel {
    fn title(&self) -> &str {
        "Alias suggestions"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Aliases)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// New this week.
// ---------------------------------------------------------------------------------------

/// Commands first used in the last seven days.
pub struct NewPanel {
    /// The shared loader.
    loader: Loader,
}

impl NewPanel {
    /// A new-this-week panel over `loader`.
    pub fn new(loader: Loader) -> NewPanel {
        NewPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(s) = stats_of(&self.loader) else {
            return no_stats(look, &self.loader, width);
        };
        if s.new.is_empty() {
            return vec![muted(theme, "No new commands in the last 7 days")];
        }
        let highlight = Style::new()
            .fg(color(theme.bg))
            .bg(color(look.card))
            .add_modifier(Modifier::BOLD);
        let items: Vec<Vec<Span<'static>>> = s
            .new
            .iter()
            .filter(|n| search.is_empty() || sw::find(&n.name, search).is_some())
            .map(|n| {
                let hit = sw::find(&n.name, search);
                let mut spans = highlighted(
                    &n.name,
                    hit.as_ref(),
                    Style::new().fg(color(look.card)),
                    highlight,
                );
                spans.push(word(
                    theme,
                    format!(" {}× · first {}", n.uses, when(n.first)),
                ));
                spans
            })
            .collect();
        if items.is_empty() {
            return vec![matches_line(look, 0, search)];
        }
        let mut lines = summary(
            theme,
            &[(s.new.len().to_string(), "first used this week")],
            width,
        );
        lines.extend(widgets::flow(
            Vec::new(),
            items,
            word(theme, "   "),
            0,
            usize::from(width),
        ));
        lines
    }
}

impl Panel for NewPanel {
    fn title(&self) -> &str {
        "New this week"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::NewCommands)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), true)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Shell activity (fill card): per day and busiest hours.
// ---------------------------------------------------------------------------------------

/// The most days the activity chart covers.
const MAX_DAYS: usize = 180;

/// Below this width the hours chart is dropped and only its summary stays.
const SIDE_BY_SIDE: u16 = 70;

/// Commands per day and per hour of the day, as braille bars side by side. A fill card.
pub struct ActivityPanel {
    /// The shared loader.
    loader: Loader,
}

impl ActivityPanel {
    /// An activity panel over `loader`.
    pub fn new(loader: Loader) -> ActivityPanel {
        ActivityPanel { loader }
    }

    /// The per-day chart's lines in `width` × `height`, with `today` as a day number.
    fn days(look: Look, s: &Stats, width: u16, height: u16, today: i64) -> Vec<Line<'static>> {
        let theme = look.theme;
        if s.per_day.is_empty() {
            return vec![muted(theme, "No timed history (fish records times)")];
        }
        // One day per cell (two dot columns), up to the width.
        let days = usize::from(width).clamp(7, MAX_DAYS);
        let mut counts = vec![0usize; days];
        for &(day, n) in &s.per_day {
            if let Ok(back) = usize::try_from(today - day)
                && back < days
            {
                counts[days - 1 - back] += n;
            }
        }
        let shown: usize = counts.iter().sum();
        let in_days = format!("in {days} days");
        let mut pairs = vec![
            (shown.to_string(), in_days.as_str()),
            (counts[days - 1].to_string(), "today"),
        ];
        let busiest_label;
        if let Some((i, n)) = counts
            .iter()
            .enumerate()
            .max_by_key(|&(i, n)| (*n, i))
            .filter(|(_, n)| **n > 0)
        {
            busiest_label = format!("on {}", day_name(today - (days - 1 - i) as i64));
            pairs.push((n.to_string(), busiest_label.as_str()));
        }
        let mut lines = summary(theme, &pairs, width);
        let rows = usize::from(height).saturating_sub(lines.len() + 1);
        if rows > 0 {
            let (samples, _) = month_columns(&counts, usize::from(width));
            let top = counts.iter().copied().max().unwrap_or(1).max(1) as f64;
            lines.extend(crate::graph::braille(
                theme,
                look.card,
                &samples,
                top,
                width,
                rows as u16,
            ));
            lines.push(ends(theme, &format!("{days} days ago"), "today", width));
        }
        lines
    }

    /// The busiest-hours chart's lines in `width` × `height`.
    fn hours(look: Look, s: &Stats, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some((busiest, n)) = s
            .per_hour
            .iter()
            .enumerate()
            .max_by_key(|&(h, n)| (*n, std::cmp::Reverse(h)))
            .map(|(h, n)| (h, *n))
            .filter(|(_, n)| *n > 0)
        else {
            return Vec::new();
        };
        let mut lines = vec![Line::from(vec![
            word(theme, "Busiest "),
            number(
                theme,
                format!("{busiest:02}:00–{:02}:00", (busiest + 1) % 24),
            ),
            word(theme, format!(" ({n})")),
        ])];
        let rows = usize::from(height).saturating_sub(2);
        if rows > 0 {
            let (samples, starts) = month_columns(&s.per_hour, usize::from(width));
            lines.extend(crate::graph::braille(
                theme,
                look.card,
                &samples,
                n as f64,
                width,
                rows as u16,
            ));
            // Hour labels every six hours, under their bars.
            let mut text = String::new();
            for hour in [0usize, 6, 12, 18] {
                let at = starts[hour];
                let used = text.chars().count();
                if at >= used {
                    text.push_str(&" ".repeat(at - used));
                    text.push_str(&format!("{hour:02}"));
                }
            }
            lines.push(muted(theme, text));
        }
        lines
    }
}

impl Panel for ActivityPanel {
    fn title(&self) -> &str {
        "Shell activity"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Activity)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size {
            height: 6,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let look = ctx.look();
        let Some(s) = stats_of(&self.loader) else {
            frame.render_widget(
                Paragraph::new(no_stats(look, &self.loader, area.width)),
                area,
            );
            return;
        };
        let today = commands::today_number();
        if area.width < SIDE_BY_SIDE {
            // Narrow: days only, with the busiest hour as its own line at the bottom.
            let mut lines = Self::days(look, &s, area.width, area.height.saturating_sub(1), today);
            lines.extend(Self::hours(look, &s, area.width, 1));
            frame.render_widget(Paragraph::new(lines), area);
            return;
        }
        // Wide: days on the left two thirds, hours on the right, three columns apart.
        let left = (area.width - 3) * 2 / 3;
        let right = area.width - 3 - left;
        let left_area = Rect::new(area.x, area.y, left, area.height);
        let right_area = Rect::new(area.x + left + 3, area.y, right, area.height);
        frame.render_widget(
            Paragraph::new(Self::days(look, &s, left, area.height, today)),
            left_area,
        );
        frame.render_widget(
            Paragraph::new(Self::hours(look, &s, right, area.height)),
            right_area,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{New, Recent, Suggestion};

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

    /// A loader holding sample statistics (and, if `full`, sample full lines).
    fn loaded(full: bool) -> Loader {
        let mut per_hour = [0; 24];
        per_hour[17] = 5;
        let stats = Stats {
            top: vec![("git".into(), 6), ("ls".into(), 3), ("cargo".into(), 1)],
            total: 10,
            subcommands: vec![("git status".into(), 4), ("cargo build".into(), 1)],
            suggestions: vec![Suggestion {
                alias: "gst".into(),
                expands: "git status".into(),
                uses: 40,
                saves: 280,
            }],
            new: vec![New {
                name: "zoxide".into(),
                first: commands_now() - 3600,
                uses: 3,
            }],
            recent: vec![
                Recent {
                    names: vec!["cat".into(), "grep".into()],
                    when: Some(commands_now() - 60),
                },
                Recent {
                    names: vec!["git".into()],
                    when: None,
                },
            ],
            per_day: vec![(commands::today_number(), 3)],
            per_hour,
            sources: vec!["fish"],
        };
        let loader = Loader::new();
        loader.stats.start(move || Arc::new(stats));
        loader.stats.wait_briefly(Duration::from_secs(2));
        if full {
            let task = Task::new();
            task.start(|| {
                Arc::new(vec![Entry {
                    line: "cat notes.txt | grep todo".into(),
                    when: None,
                }])
            });
            task.wait_briefly(Duration::from_secs(2));
            *loader.lines.borrow_mut() = Some(task);
        }
        loader
    }

    /// Now, in seconds since 1970.
    fn commands_now() -> i64 {
        chrono::Local::now().timestamp()
    }

    #[test]
    fn history_shows_names_unless_full_lines_are_asked_for() {
        let loader = loaded(true);
        let panel = HistoryPanel::new(loader.clone());
        let names = text(&panel.lines(Look::for_measuring(), "", 100, false));
        assert!(names.contains("cat | grep"), "{names}");
        assert!(!names.contains("notes.txt"), "{names}");
        let full = text(&panel.lines(Look::for_measuring(), "", 100, true));
        assert!(full.contains("cat notes.txt | grep todo"), "{full}");
        // Searching full lines matches arguments; searching names doesn't.
        let found = text(&panel.lines(Look::for_measuring(), "todo", 100, true));
        assert!(found.contains("1 match"), "{found}");
        let names_found = text(&panel.lines(Look::for_measuring(), "todo", 100, false));
        assert!(names_found.contains("No matches"), "{names_found}");
    }

    #[test]
    fn hiding_full_lines_drops_them() {
        let loader = loaded(true);
        assert!(loader.lines().is_some());
        loader.reveal(false);
        assert!(loader.lines().is_none());
        // Without the lines, the full view says it's reading rather than showing anything.
        let t = text(&HistoryPanel::new(loader).lines(Look::for_measuring(), "", 100, true));
        assert!(t.contains("Reading"), "{t}");
    }

    #[test]
    fn ranked_cards_alias_and_new() {
        let look = Look::for_measuring();
        let loader = loaded(false);
        let top = text(&TopPanel::new(loader.clone()).lines(look, "", 50));
        assert!(
            top.starts_with("10 commands · 3 different · fish history"),
            "{top}"
        );
        assert!(top.contains(" 6  60%"), "{top}");
        let subs = text(&SubcommandsPanel::new(loader.clone()).lines(look, "", 50));
        assert!(subs.contains("git status"), "{subs}");
        let alias = text(&AliasPanel::new(loader.clone()).lines(look, "", 60));
        assert!(
            alias.contains("gst → git status  40× · saves 280 keys"),
            "{alias}"
        );
        assert!(alias.contains("fish: abbr -a gst 'git status'"), "{alias}");
        // A narrow card shortens the wording instead of cutting the number off.
        let alias = text(&AliasPanel::new(loader.clone()).lines(look, "", 32));
        assert!(
            alias.contains("gst → git status  40× · 280 keys\n"),
            "{alias}"
        );
        let alias = text(&AliasPanel::new(loader.clone()).lines(look, "", 24));
        assert!(alias.contains("gst → git status  40×\n"), "{alias}");
        let new = text(&NewPanel::new(loader).lines(look, "", 80));
        assert!(new.contains("zoxide 3× · first today"), "{new}");
        assert_eq!(keys(2250), "2.2k keys");
    }

    #[test]
    fn activity_charts_fill_their_height() {
        let loader = loaded(false);
        let s = loader.stats().unwrap();
        let today = commands::today_number();
        let days = ActivityPanel::days(Look::for_measuring(), &s, 60, 8, today);
        assert_eq!(days.len(), 8);
        assert!(
            text(&days).starts_with("3 in 60 days · 3 today"),
            "{}",
            text(&days)
        );
        let hours = ActivityPanel::hours(Look::for_measuring(), &s, 48, 6);
        assert!(text(&hours).starts_with("Busiest 17:00–18:00 (5)"));
        assert_eq!(hours.len(), 6);
    }
}
