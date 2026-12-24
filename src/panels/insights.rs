//! The Insights view's panels: Backups, Top commands, Failed services and Orphans, plus
//! two graphs that fill the spare height: shell activity per day and busiest hours.
//!
//! Data comes from [`crate::insights`] in two background tasks shared by every card:
//! - **slow** (reading shell history and the package database, ~0.3 s): on the first
//!   visit, on `r`, and every 10 minutes while the view is open;
//! - **fast** (a few `systemctl` calls for failed units and backups): on the first visit,
//!   on `r`, and every minute while the view is open, since a backup or a failure can
//!   happen any time.
//!
//! Command counts hold names and numbers only; arguments never leave the reader.

use std::sync::Arc;
use std::time::Duration;

use chrono::{Local, TimeZone};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::config::Config;
use crate::facts::format_bytes;
use crate::insights::{self, Backup, Commands, Orphan, Services};
use crate::panel::{Ctx, Panel, Size, card_width};
use crate::sw;
use crate::theme::{Card, Rgb, Theme, color};
use crate::widgets::{self, Look};

use super::lists::*;

/// How often the slow data (history, orphans) is re-read while the view is open.
const SLOW_EVERY: Duration = Duration::from_secs(600);

/// How often failed units and backups are re-read while the view is open.
const FAST_EVERY: Duration = Duration::from_secs(60);

/// How many commands the Top commands card ranks.
const TOP: usize = 10;

/// Shell history and orphans: the slow part.
#[derive(Debug, Default)]
struct Slow {
    /// Command counts; `None` when there's no fish or bash history.
    commands: Option<Commands>,
    /// Orphan packages; `None` without pacman.
    orphans: Option<Vec<Orphan>>,
}

/// Failed units and backups: the fast part.
#[derive(Debug, Default)]
struct Fast {
    /// Failed units; `None` without systemd.
    services: Option<Services>,
    /// One record per configured restic unit.
    backups: Vec<Backup>,
}

/// The two loaders, shared by every Insights card (cloning shares the tasks).
#[derive(Clone)]
pub struct Loader {
    /// History and orphans.
    slow: Task<Arc<Slow>>,
    /// Failed units and backups.
    fast: Task<Arc<Fast>>,
    /// The restic units to look up (`restic_units` in tuxforge.conf).
    units: Arc<Vec<String>>,
}

impl Loader {
    /// A loader for the units in `config`.
    pub fn new(config: &Config) -> Loader {
        Loader {
            slow: Task::new(),
            fast: Task::new(),
            units: Arc::new(config.restic_units.clone()),
        }
    }

    /// Starts both reads and gives them a moment, so the first frame is usually complete.
    fn refresh(&self) {
        self.start_slow();
        self.start_fast();
        self.fast.wait_briefly(Duration::from_millis(300));
        self.slow.wait_briefly(Duration::from_millis(300));
    }

    /// Starts the slow read (nothing happens if one is running).
    fn start_slow(&self) {
        self.slow.start(|| {
            Arc::new(Slow {
                commands: insights::commands(),
                orphans: insights::orphans(),
            })
        });
    }

    /// Starts the fast read.
    fn start_fast(&self) {
        let units = Arc::clone(&self.units);
        self.fast.start(move || {
            Arc::new(Fast {
                services: insights::services(),
                backups: insights::backups(&units),
            })
        });
    }

    /// Re-reads whatever is due.
    fn tick(&self) {
        if self.slow.age().is_some_and(|a| a >= SLOW_EVERY) {
            self.start_slow();
        }
        if self.fast.age().is_some_and(|a| a >= FAST_EVERY) {
            self.start_fast();
        }
    }
}

/// "Reading…" while a first read runs.
fn reading(theme: &Theme) -> Vec<Line<'static>> {
    vec![muted(theme, "Reading…")]
}

/// Bold text in `rgb`.
fn bold(rgb: Rgb, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new().fg(color(rgb)).add_modifier(Modifier::BOLD),
    )
}

/// A local time as "today 13:00", "yesterday 13:05", "Dec 21 13:05" or "Dec 21 2025".
fn when(secs: i64) -> String {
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
fn span(secs: i64) -> String {
    let secs = secs.max(0);
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        3600..172_800 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

// ---------------------------------------------------------------------------------------
// Backups.
// ---------------------------------------------------------------------------------------

/// Each restic unit's last run: when, the result, how long it took, and the next run.
pub struct BackupsPanel {
    /// The shared loader.
    loader: Loader,
}

impl BackupsPanel {
    /// A backups panel over `loader`.
    pub fn new(loader: Loader) -> BackupsPanel {
        BackupsPanel { loader }
    }

    /// The panel's text at `width` columns, as of `now` (seconds since 1970).
    fn lines(&self, look: Look, width: u16, now: i64) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(fast) = self.loader.fast.value() else {
            return reading(theme);
        };
        if fast.backups.is_empty() {
            return vec![muted(theme, "No units set (restic_units in tuxforge.conf)")];
        }
        let name_width = fast
            .backups
            .iter()
            .map(|b| b.unit.chars().count())
            .max()
            .unwrap_or(0);
        let mut lines = Vec::new();
        for b in &fast.backups {
            // The unit name leads; the facts wrap under it, lined up after the name.
            let lead = vec![Span::styled(
                format!("{:<name_width$}  ", b.unit),
                Style::new()
                    .fg(color(look.card))
                    .add_modifier(Modifier::BOLD),
            )];
            lines.extend(widgets::flow(
                lead,
                backup_items(look, b, now),
                word(theme, " · "),
                name_width + 2,
                usize::from(width),
            ));
        }
        lines
    }
}

/// The state of one backup as items for a line: "last run today 13:00", "success",
/// "took 9 s", "next in 15 h", the description. Success, failure and lateness are health,
/// so they use the status colours.
fn backup_items(look: Look, b: &Backup, now: i64) -> Vec<Vec<Span<'static>>> {
    let theme = look.theme;
    if !b.found {
        return vec![
            vec![word(theme, "not found as a user or system unit")],
            vec![word(theme, "set restic_units in tuxforge.conf")],
        ];
    }
    let mut items = Vec::new();
    if b.running {
        let mut item = vec![bold(look.card, "running now")];
        if let Some(start) = b.started {
            item.push(word(theme, format!(" for {}", span(now - start))));
        }
        items.push(item);
    } else if let Some(ended) = b.ended.or(b.last_trigger) {
        items.push(vec![word(theme, "last run "), number(theme, when(ended))]);
        match b.success {
            Some(true) => items.push(vec![bold(theme.ok, "success")]),
            Some(false) => items.push(vec![bold(
                theme.danger,
                format!("failed ({})", b.result.as_deref().unwrap_or("error")),
            )]),
            None => {}
        }
        if let (Some(start), Some(end)) = (b.started, b.ended)
            && end >= start
        {
            items.push(vec![word(theme, format!("took {}", span(end - start)))]);
        }
        // Overdue: more than twice the timer's interval since the last run.
        if let (Some(next), Some(last)) = (b.next, b.last_trigger)
            && next > last
            && now - ended > 2 * (next - last)
        {
            items.push(vec![bold(theme.warn, "overdue")]);
        }
    } else {
        items.push(vec![word(theme, "no run on record")]);
    }
    if let Some(next) = b.next {
        items.push(vec![word(theme, format!("next in {}", span(next - now)))]);
    }
    if !b.description.is_empty() {
        items.push(vec![word(theme, b.description.clone())]);
    }
    items
}

impl Panel for BackupsPanel {
    fn title(&self) -> &str {
        "Backups"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Backups)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), wide_width(available), now());
        sized(lines.len(), true)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
    }

    fn tick(&mut self) {
        self.loader.tick();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), area.width, now());
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// Now, in seconds since 1970.
fn now() -> i64 {
    i64::try_from(crate::updates::now()).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------
// Top commands.
// ---------------------------------------------------------------------------------------

/// The most used commands as bars, with counts and shares.
pub struct CommandsPanel {
    /// The shared loader.
    loader: Loader,
}

impl CommandsPanel {
    /// A top-commands panel over `loader`.
    pub fn new(loader: Loader) -> CommandsPanel {
        CommandsPanel { loader }
    }

    /// The panel's text at `width` columns. With a search, the top matching commands.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let Some(c) = slow.commands.as_ref() else {
            return vec![muted(theme, "not available: no fish or bash history")];
        };
        let mut lines = summary(
            theme,
            &[
                (c.total.to_string(), "commands"),
                (c.top.len().to_string(), "different"),
                (c.sources.join(" + "), "history"),
            ],
            width,
        );
        let top: Vec<&(String, usize)> = c
            .top
            .iter()
            .filter(|(n, _)| search.is_empty() || sw::find(n, search).is_some())
            .take(TOP)
            .collect();
        if top.is_empty() {
            lines.push(matches_line(look, 0, search));
            return lines;
        }
        let most = top[0].1.max(1) as f64;
        let name_width = top
            .iter()
            .map(|(n, _)| n.chars().count())
            .max()
            .unwrap_or(0)
            .min(16);
        let count_width = top[0].1.to_string().len();
        // Name, bar, count and share: "git  ████▌  901  21%".
        let bar_width = usize::from(width).saturating_sub(name_width + count_width + 7);
        let highlight = Style::new()
            .fg(color(theme.bg))
            .bg(color(look.card))
            .add_modifier(Modifier::BOLD);
        for (name, n) in top {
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
            let share = *n as f64 * 100.0 / c.total.max(1) as f64;
            spans.push(word(theme, format!(" {share:>3.0}%")));
            lines.push(Line::from(spans));
        }
        lines
    }
}

impl Panel for CommandsPanel {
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

// ---------------------------------------------------------------------------------------
// Failed services.
// ---------------------------------------------------------------------------------------

/// systemd units in the failed state, system and user, and each manager's state.
pub struct FailedPanel {
    /// The shared loader.
    loader: Loader,
}

impl FailedPanel {
    /// A failed-services panel over `loader`.
    pub fn new(loader: Loader) -> FailedPanel {
        FailedPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(fast) = self.loader.fast.value() else {
            return reading(theme);
        };
        let Some(s) = fast.services.as_ref() else {
            return vec![muted(theme, "not available: systemctl not found")];
        };
        let mut lines = Vec::new();
        if s.failed.is_empty() {
            lines.push(Line::from(bold(theme.ok, "No failed units")));
        } else {
            lines.push(Line::from(vec![
                bold(theme.danger, s.failed.len().to_string()),
                bold(
                    theme.danger,
                    if s.failed.len() == 1 {
                        " failed unit"
                    } else {
                        " failed units"
                    },
                ),
            ]));
        }
        // Each manager's overall state: "running" is fine, anything else is a warning.
        let mut states = Vec::new();
        for (label, state) in [("system", &s.system_state), ("user", &s.user_state)] {
            if let Some(state) = state {
                if !states.is_empty() {
                    states.push(word(theme, " · "));
                }
                states.push(word(theme, format!("{label} ")));
                let rgb = match state.as_str() {
                    "running" => theme.ok,
                    "degraded" => theme.danger,
                    _ => theme.warn,
                };
                states.push(Span::styled(state.clone(), Style::new().fg(color(rgb))));
            }
        }
        if !states.is_empty() {
            lines.push(Line::from(states));
        }
        let shown: Vec<_> = s
            .failed
            .iter()
            .filter(|f| search.is_empty() || sw::find(&f.unit, search).is_some())
            .collect();
        if !s.failed.is_empty() {
            lines.push(Line::default());
            if shown.is_empty() {
                lines.push(matches_line(look, 0, search));
            }
        }
        for f in shown {
            let mut spans = vec![Span::styled(
                f.unit.clone(),
                Style::new()
                    .fg(color(look.card))
                    .add_modifier(Modifier::BOLD),
            )];
            if f.user {
                spans.push(word(theme, " (user)"));
            }
            lines.push(Line::from(spans));
            if !f.description.is_empty() {
                lines.push(muted(
                    theme,
                    format!(
                        "  {}",
                        widgets::truncate(&f.description, usize::from(width).saturating_sub(2))
                    ),
                ));
            }
        }
        lines
    }
}

impl Panel for FailedPanel {
    fn title(&self) -> &str {
        "Failed services"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::FailedUnits)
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
// Orphans.
// ---------------------------------------------------------------------------------------

/// Packages installed as dependencies that nothing needs any more (`pacman -Qdt`).
pub struct OrphansPanel {
    /// The shared loader.
    loader: Loader,
}

impl OrphansPanel {
    /// An orphans panel over `loader`.
    pub fn new(loader: Loader) -> OrphansPanel {
        OrphansPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let Some(orphans) = slow.orphans.as_ref() else {
            return vec![muted(theme, "not available: pacman not found")];
        };
        if orphans.is_empty() {
            return vec![
                Line::from(bold(theme.ok, "No orphans")),
                muted(theme, "Every dependency is still needed"),
            ];
        }
        let size: u64 = orphans.iter().map(|o| o.size).sum();
        let mut lines = summary(
            theme,
            &[
                (orphans.len().to_string(), "orphans"),
                (format_bytes(size), "could be freed"),
            ],
            width,
        );
        lines.push(Line::default());
        let entries = orphans
            .iter()
            .filter_map(|o| {
                let hit = sw::find(&o.name, search);
                (search.is_empty() || hit.is_some()).then(|| Entry {
                    name: o.name.clone(),
                    hit,
                    detail: format_bytes(o.size),
                    dim: false,
                })
            })
            .collect();
        list_with_search(look, &mut lines, entries, search, width);
        lines
    }
}

impl Panel for OrphansPanel {
    fn title(&self) -> &str {
        "Orphans"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Orphans)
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
// Shell activity and busiest hours (fill cards).
// ---------------------------------------------------------------------------------------

/// The most days the activity chart covers.
const MAX_DAYS: usize = 180;

/// Commands per day as a braille bar chart. A fill card: it takes spare height and is
/// hidden first in small windows.
pub struct ActivityPanel {
    /// The shared loader.
    loader: Loader,
}

impl ActivityPanel {
    /// An activity panel over `loader`.
    pub fn new(loader: Loader) -> ActivityPanel {
        ActivityPanel { loader }
    }

    /// The panel's text in `width` × `height`, with `today` as a day number.
    fn lines(&self, look: Look, width: u16, height: u16, today: i64) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let Some(c) = slow.commands.as_ref().filter(|c| !c.per_day.is_empty()) else {
            return vec![muted(
                theme,
                "No timed history (fish records times; bash only with HISTTIMEFORMAT)",
            )];
        };
        // One day per cell (two dot columns), up to the width.
        let days = usize::from(width).clamp(7, MAX_DAYS);
        let mut counts = vec![0usize; days];
        for &(day, n) in &c.per_day {
            if let Ok(back) = usize::try_from(today - day)
                && back < days
            {
                counts[days - 1 - back] += n;
            }
        }
        let shown: usize = counts.iter().sum();
        let busiest = counts
            .iter()
            .enumerate()
            .max_by_key(|&(i, n)| (*n, i))
            .map(|(i, n)| (today - (days - 1 - i) as i64, *n));
        let in_days = format!("commands in {days} days");
        let mut pairs = vec![
            (shown.to_string(), in_days.as_str()),
            (counts[days - 1].to_string(), "today"),
        ];
        let busiest_label;
        if let Some((day, n)) = busiest.filter(|b| b.1 > 0) {
            busiest_label = format!("on {}, the busiest day", day_name(day));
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
}

/// A day number as "Dec 3".
fn day_name(day: i64) -> String {
    chrono::NaiveDate::from_ymd_opt(1970, 1, 1)
        .and_then(|e| e.checked_add_signed(chrono::Duration::days(day)))
        .map(|d| d.format("%b %-d").to_string())
        .unwrap_or_default()
}

/// A muted axis line with `left` and `right` at the two ends.
fn ends(theme: &Theme, left: &str, right: &str, width: u16) -> Line<'static> {
    let gap = usize::from(width).saturating_sub(left.chars().count() + right.chars().count());
    muted(theme, format!("{left}{}{right}", " ".repeat(gap)))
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
        let lines = self.lines(
            ctx.look(),
            area.width,
            area.height,
            insights::today_number(),
        );
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// Commands by hour of the day, as 24 braille bars. A fill card.
pub struct HoursPanel {
    /// The shared loader.
    loader: Loader,
}

impl HoursPanel {
    /// A busiest-hours panel over `loader`.
    pub fn new(loader: Loader) -> HoursPanel {
        HoursPanel { loader }
    }

    /// The panel's text in `width` × `height`.
    fn lines(&self, look: Look, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let Some(c) = slow
            .commands
            .as_ref()
            .filter(|c| c.per_hour.iter().any(|&n| n > 0))
        else {
            return vec![muted(theme, "No timed history")];
        };
        let (busiest, n) = c
            .per_hour
            .iter()
            .enumerate()
            .max_by_key(|&(h, n)| (*n, std::cmp::Reverse(h)))
            .map(|(h, n)| (h, *n))
            .unwrap_or((0, 0));
        let label = format!("{busiest:02}:00–{:02}:00", (busiest + 1) % 24);
        let mut lines = vec![Line::from(vec![
            word(theme, "Busiest "),
            number(theme, label),
            word(theme, format!(" ({n} commands)")),
        ])];
        let rows = usize::from(height).saturating_sub(2);
        if rows > 0 {
            let (samples, starts) = month_columns(&c.per_hour, usize::from(width));
            let top = n.max(1) as f64;
            lines.extend(crate::graph::braille(
                theme,
                look.card,
                &samples,
                top,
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

impl Panel for HoursPanel {
    fn title(&self) -> &str {
        "Busiest hours"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Hours)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size {
            height: 6,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), area.width, area.height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::insights::Failed;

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

    /// A loader already holding `slow` and `fast`, never touching the system.
    fn loaded(slow: Slow, fast: Fast) -> Loader {
        let loader = Loader::new(&Config::default());
        loader.slow.start(move || Arc::new(slow));
        loader.fast.start(move || Arc::new(fast));
        loader.slow.wait_briefly(Duration::from_secs(2));
        loader.fast.wait_briefly(Duration::from_secs(2));
        loader
    }

    /// Sample data: three commands, one failed unit, one orphan, two backups.
    fn sample(now: i64, today: i64) -> Loader {
        let mut per_hour = [0; 24];
        per_hour[17] = 5;
        per_hour[9] = 2;
        let commands = Commands {
            top: vec![("git".into(), 6), ("ls".into(), 3), ("cargo".into(), 1)],
            total: 10,
            per_day: vec![(today - 3, 4), (today, 3)],
            per_hour,
            sources: vec!["fish", "bash"],
        };
        loaded(
            Slow {
                commands: Some(commands),
                orphans: Some(vec![Orphan {
                    name: "libold".into(),
                    size: 2 << 20,
                }]),
            },
            Fast {
                services: Some(Services {
                    failed: vec![Failed {
                        unit: "foo.service".into(),
                        description: "Foo daemon".into(),
                        user: true,
                    }],
                    system_state: Some("degraded".into()),
                    user_state: Some("running".into()),
                }),
                backups: vec![
                    Backup {
                        unit: "restic-backup".into(),
                        found: true,
                        user: true,
                        description: "Restic backup".into(),
                        started: Some(now - 3609),
                        ended: Some(now - 3600),
                        success: Some(true),
                        result: Some("success".into()),
                        running: false,
                        next: Some(now + 15 * 3600),
                        last_trigger: Some(now - 3609),
                    },
                    Backup {
                        unit: "missing".into(),
                        ..Backup::default()
                    },
                ],
            },
        )
    }

    #[test]
    fn backups_show_last_run_result_and_next() {
        let now = 1_800_000_000;
        let panel = BackupsPanel::new(sample(now, 0));
        let t = text(&panel.lines(Look::for_measuring(), 160, now));
        assert!(t.contains("restic-backup  last run"), "{t}");
        assert!(
            t.contains("· success · took 9 s · next in 15 h · Restic backup"),
            "{t}"
        );
        assert!(t.contains("missing        not found"), "{t}");
    }

    #[test]
    fn an_old_backup_is_overdue_and_a_failure_is_red() {
        let theme = &crate::theme::THEMES[0];
        let look = Look {
            theme,
            card: theme.card(Card::Backups),
        };
        let now = 1_800_000_000;
        let b = Backup {
            unit: "x".into(),
            found: true,
            ended: Some(now - 10 * 86_400),
            success: Some(false),
            result: Some("exit-code".into()),
            next: Some(now + 3600),
            last_trigger: Some(now - 86_400 + 3600),
            ..Backup::default()
        };
        let spans: Vec<Span> = backup_items(look, &b, now).into_iter().flatten().collect();
        let find = |s: &str| {
            spans
                .iter()
                .find(|x| x.content.contains(s))
                .unwrap()
                .style
                .fg
        };
        assert_eq!(find("failed (exit-code)"), Some(color(theme.danger)));
        assert_eq!(find("overdue"), Some(color(theme.warn)));
    }

    #[test]
    fn top_commands_as_bars_with_search() {
        let panel = CommandsPanel::new(sample(0, 0));
        let lines = panel.lines(Look::for_measuring(), "", 50);
        let t = text(&lines);
        assert!(
            t.starts_with("10 commands · 3 different · fish + bash history"),
            "{t}"
        );
        assert!(t.contains("git   ") && t.contains(" 6  60%"), "{t}");
        assert!(lines[1..].iter().all(|l| l.width() == 50), "{t}");
        let found = text(&panel.lines(Look::for_measuring(), "car", 50));
        assert!(
            found.contains("cargo") && !found.contains("git "),
            "{found}"
        );
    }

    #[test]
    fn failed_units_and_orphans() {
        let loader = sample(0, 0);
        let failed = text(&FailedPanel::new(loader.clone()).lines(Look::for_measuring(), "", 40));
        assert!(
            failed.starts_with("1 failed unit\nsystem degraded · user running"),
            "{failed}"
        );
        assert!(
            failed.contains("foo.service (user)\n  Foo daemon"),
            "{failed}"
        );
        let orphans = text(&OrphansPanel::new(loader).lines(Look::for_measuring(), "", 40));
        assert!(
            orphans.contains("1 orphans · 2.0 MiB could be freed"),
            "{orphans}"
        );
        assert!(orphans.contains("libold 2.0 MiB"), "{orphans}");
    }

    #[test]
    fn activity_and_hours_fill_their_height() {
        let today = 20_000;
        let loader = sample(0, today);
        let lines = ActivityPanel::new(loader.clone()).lines(Look::for_measuring(), 80, 8, today);
        let t = text(&lines);
        assert!(
            t.starts_with("7 commands in 80 days · 3 today · 4 on "),
            "{t}"
        );
        assert!(t.contains("80 days ago") && t.contains("today"), "{t}");
        assert_eq!(lines.len(), 8, "{t}");
        let lines = HoursPanel::new(loader).lines(Look::for_measuring(), 48, 6);
        let t = text(&lines);
        assert!(t.starts_with("Busiest 17:00–18:00 (5 commands)"), "{t}");
        assert!(t.contains("00") && t.contains("18"), "{t}");
        assert_eq!(lines.len(), 6, "{t}");
    }

    #[test]
    fn times_and_spans() {
        assert_eq!(span(9), "9 s");
        assert_eq!(span(15 * 3600), "15 h");
        assert_eq!(span(6 * 86_400), "6 days");
        assert!(when(now()).starts_with("today "));
    }
}
