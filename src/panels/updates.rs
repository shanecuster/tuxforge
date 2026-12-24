//! The Updates view's panels: a Status card, one card per update source (repo, AUR,
//! Flatpak, firmware), and an Upgrade history graph that fills the spare height.
//!
//! **Report only.** Nothing here installs, downloads or syncs into the system; see
//! [`crate::updates`] for the commands.
//!
//! **When checks run.** Every check needs the network, so each runs in its own background
//! task and the screen never waits for one. On the first visit, only sources whose last
//! answer (kept in `~/.cache/tuxforge`) is over an hour old are checked; `r` checks them
//! all now. While the view is open, checks repeat hourly, and the repo and AUR checks also
//! re-run as soon as packages change (you upgraded, so the list is out of date).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::panel::{Ctx, Panel, Size, card_width};
use crate::sw::{
    self,
    manager::{Day, History, Manager, Upgrade},
};
use crate::theme::{Card, Rgb, Theme, color};
use crate::updates::{self, Check, Outcome, Source, Update};
use crate::widgets::{Look, flow};

use super::lists::*;
use super::software::{ago, today};

/// A source is checked again once its last answer is this old.
const RECHECK_AFTER: u64 = 60 * 60;

/// A failed check (no network, say) is tried again after this long.
const RETRY_FAILED_AFTER: u64 = 10 * 60;

/// How often the open view looks at pacman's log for a new upgrade.
const LOG_EVERY: Duration = Duration::from_secs(10);

/// The most weeks the upgrade chart covers.
const MAX_WEEKS: usize = 26;

/// Most rows of the "recently upgraded" list.
const RECENT: usize = 8;

/// How many of the latest upgrades are kept for the "recently upgraded" list.
const KEEP_RECENT: usize = 64;

/// What the view reads from pacman's log, boiled down once when it's read so drawing each
/// second doesn't go through tens of thousands of log lines.
#[derive(Debug, Default)]
struct LogInfo {
    /// Upgrades per day: (days since 1970, count), oldest first.
    per_day: Vec<(i64, usize)>,
    /// The latest upgrade of each recently upgraded package, newest first.
    recent: Vec<Upgrade>,
    /// When the last full system upgrade started: date and "HH:MM".
    last_full: Option<(Day, String)>,
    /// Whether upgrades are on record at all ([`History::mixed`] is false).
    upgrades: bool,
}

impl LogInfo {
    /// Boils a log down to daily counts and the recent list.
    fn new(history: History) -> LogInfo {
        let upgrades = &history.upgrades;
        let mut per_day: Vec<(i64, usize)> = Vec::new();
        for day in upgrades.iter().filter_map(|u| day_number(u.date)) {
            match per_day.last_mut() {
                Some((d, n)) if *d == day => *n += 1,
                _ => per_day.push((day, 1)),
            }
        }
        let mut seen = std::collections::HashSet::new();
        let recent = upgrades
            .iter()
            .rev()
            .filter(|u| seen.insert(u.name.as_str()))
            .take(KEEP_RECENT)
            .cloned()
            .collect();
        LogInfo {
            per_day,
            recent,
            last_full: history.last_full,
            upgrades: !history.mixed,
        }
    }
}

/// The update checks, shared by every card on the view (cloning shares the same state).
#[derive(Clone)]
pub struct Checker {
    /// One background task per source, in [`Source::ALL`] order.
    tasks: Rc<[Task<Check>; 4]>,
    /// The answers loaded from the cache at start-up, until a task has a newer one.
    cached: Rc<[Option<Check>; 4]>,
    /// Whether the view has been opened (the first refresh checks only stale sources).
    visited: Rc<Cell<bool>>,
    /// Tests set this so nothing runs a real check.
    offline: bool,
    /// The system's package manager.
    manager: Option<Manager>,
    /// Which sources apply to this system, in [`Source::ALL`] order.
    applies: Rc<Cell<[bool; 4]>>,
    /// The package manager's log, read in the background.
    log: Task<Arc<LogInfo>>,
    /// When packages had last changed at the last read, to notice new upgrades.
    log_mtime: Rc<Cell<Option<SystemTime>>>,
    /// Why a reboot is needed, if one is.
    reboot: Rc<RefCell<Option<String>>>,
}

impl Checker {
    /// A checker holding whatever answers the cache has.
    pub fn new() -> Checker {
        let cached = Source::ALL.map(|s| updates::load(&updates::cache_path(s)));
        Checker::with(cached, false)
    }

    /// A checker with the given starting answers; `offline` never runs a check.
    fn with(cached: [Option<Check>; 4], offline: bool) -> Checker {
        Checker {
            tasks: Rc::new(Default::default()),
            cached: Rc::new(cached),
            visited: Rc::new(Cell::new(false)),
            offline,
            manager: if offline {
                Some(Manager::Pacman)
            } else {
                Manager::current()
            },
            applies: Rc::new(Cell::new(if offline {
                [true; 4]
            } else {
                Source::ALL.map(Source::applies)
            })),
            log: Task::new(),
            log_mtime: Rc::new(Cell::new(None)),
            reboot: Rc::new(RefCell::new(None)),
        }
    }

    /// The latest answer for `source`: a fresh check's, else the cached one.
    fn current(&self, source: Source) -> Option<Check> {
        self.tasks[source.index()]
            .value()
            .or_else(|| self.cached[source.index()].clone())
    }

    /// Whether `source` applies to this system.
    fn applies(&self, source: Source) -> bool {
        self.applies.get()[source.index()]
    }

    /// The sources that apply, in display order.
    fn sources(&self) -> impl Iterator<Item = Source> {
        Source::ALL.into_iter().filter(|&s| self.applies(s))
    }

    /// Whether `source` is being checked right now.
    fn running(&self, source: Source) -> bool {
        self.tasks[source.index()].running_for().is_some()
    }

    /// Starts a check of `source` (nothing happens if one is running, or it doesn't apply).
    fn start(&self, source: Source) {
        if !self.offline && self.applies(source) {
            self.tasks[source.index()].start(move || updates::check(source));
        }
    }

    /// Starts checks for every source whose answer is missing or out of date: over an hour
    /// old, a failure over ten minutes old, or (when `opening`, i.e. the view was just
    /// opened) a missing tool, which you may have installed since.
    fn start_stale(&self, opening: bool) {
        let now = updates::now();
        for source in Source::ALL {
            let stale = self.current(source).is_none_or(|c| {
                let age = now.saturating_sub(c.checked_at);
                match c.outcome {
                    Outcome::Unavailable(_) => opening,
                    Outcome::Failed(_) => age >= RETRY_FAILED_AFTER,
                    Outcome::Updates(_) => age >= RECHECK_AFTER,
                }
            });
            if stale {
                self.start(source);
            }
        }
    }

    /// The view was opened (first time: stale checks only) or `r` was pressed (all).
    fn refresh(&self) {
        if !self.offline {
            // Flatpak may have been installed since.
            self.applies.set(Source::ALL.map(Source::applies));
        }
        if self.visited.replace(true) {
            for source in Source::ALL {
                self.start(source);
            }
        } else {
            self.start_stale(true);
        }
        self.read_log();
        *self.reboot.borrow_mut() = updates::reboot_needed();
    }

    /// Re-reads the package manager's log in the background, noting when it changed.
    fn read_log(&self) {
        if self.offline {
            return;
        }
        let manager = self.manager;
        self.log_mtime.set(manager.and_then(Manager::changed));
        self.log.start(move || {
            let history = manager.and_then(Manager::history);
            Arc::new(LogInfo::new(history.unwrap_or_default()))
        });
    }

    /// Called each tick while the view is open: hourly re-checks, and a fresh look after
    /// packages change (a `stat` call or two every [`LOG_EVERY`]).
    fn tick(&self) {
        if self.offline {
            return;
        }
        self.start_stale(false);
        if self.log.age().is_some_and(|a| a >= LOG_EVERY)
            && self.manager.and_then(Manager::changed) != self.log_mtime.get()
        {
            // Something was installed or upgraded: the package lists are out of date.
            self.read_log();
            self.start(Source::Repo);
            self.start(Source::Aur);
            *self.reboot.borrow_mut() = updates::reboot_needed();
        }
    }

    /// The log info, once read.
    fn log(&self) -> Option<Arc<LogInfo>> {
        self.log.value()
    }
}

impl Default for Checker {
    fn default() -> Self {
        Checker::new()
    }
}

/// "just now", "4 min ago", "2 h ago", "3 days ago" for a time `secs` since 1970.
fn since(secs: u64) -> String {
    let age = updates::now().saturating_sub(secs);
    match age {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", age / 60),
        3600..86_400 => format!("{} h ago", age / 3600),
        _ => {
            let days = age / 86_400;
            format!("{days} day{} ago", if days == 1 { "" } else { "s" })
        }
    }
}

/// The card colour of each source's card.
fn source_card(source: Source) -> Card {
    match source {
        Source::Repo => Card::RepoUpdates,
        Source::Aur => Card::AurUpdates,
        Source::Flatpak => Card::FlatpakUpdates,
        Source::Firmware => Card::Firmware,
    }
}

/// What the Status card calls each source.
fn source_label(source: Source) -> &'static str {
    match source {
        Source::Repo => "repo",
        Source::Aur => "AUR",
        Source::Flatpak => "Flatpak",
        Source::Firmware => "firmware",
    }
}

/// "Can't confirm: repo and AUR checks failed", naming every source in `failed` (not empty).
fn cannot_confirm(failed: &[&str]) -> String {
    match failed {
        [one] => format!("Can't confirm: {one} check failed"),
        [rest @ .., last] => {
            format!(
                "Can't confirm: {} and {last} checks failed",
                rest.join(", ")
            )
        }
        [] => "Can't confirm".into(),
    }
}

/// Bold text in `rgb`.
fn bold(rgb: Rgb, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new().fg(color(rgb)).add_modifier(Modifier::BOLD),
    )
}

// ---------------------------------------------------------------------------------------
// Status.
// ---------------------------------------------------------------------------------------

/// The overview: how many updates are pending from where, when it was checked, the last
/// full upgrade, and whether a reboot is needed.
pub struct StatusPanel {
    /// The shared checks.
    checker: Checker,
}

impl StatusPanel {
    /// A status panel over `checker`.
    pub fn new(checker: Checker) -> StatusPanel {
        StatusPanel { checker }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        // Sources that don't apply have no answer and aren't mentioned.
        let checks = Source::ALL.map(|s| {
            let check = self.checker.current(s);
            check.filter(|_| self.checker.applies(s))
        });
        let any_running = Source::ALL.iter().any(|&s| self.checker.running(s));

        // Line 1: the total, then each source's count in its card's colour.
        let counts: Vec<Option<usize>> = checks
            .iter()
            .map(|c| match c.as_ref().map(|c| &c.outcome) {
                Some(Outcome::Updates(list)) => Some(list.len()),
                _ => None,
            })
            .collect();
        let total: usize = counts.iter().flatten().sum();
        let mut first = Vec::new();
        let failed: Vec<&str> = Source::ALL
            .iter()
            .filter(|s| {
                let check = checks[s.index()].as_ref();
                check.is_some_and(|c| matches!(c.outcome, Outcome::Failed(_)))
            })
            .map(|&s| source_label(s))
            .collect();
        // "Up to date" only once every source that can answer has answered, and none failed.
        let unanswered = Source::ALL
            .iter()
            .any(|&s| checks[s.index()].is_none() && self.checker.running(s));
        if total == 0 && unanswered {
            first.push(word(theme, "Checking for updates…"));
        } else if total == 0 && !failed.is_empty() {
            // A failed check could be hiding updates, so say which one.
            first.push(bold(theme.warn, cannot_confirm(&failed)));
        } else if counts.iter().all(Option::is_none) {
            // Nothing failed, but nothing answered either: every tool is missing.
            first.push(word(theme, "Nothing to check updates with"));
        } else if total == 0 {
            // Up to date is good health, so it's in the status green.
            first.push(bold(theme.ok, "Up to date"));
        } else {
            first.push(number(theme, total.to_string()));
            first.push(word(
                theme,
                if total == 1 {
                    " update pending"
                } else {
                    " updates pending"
                },
            ));
        }
        let mut groups = vec![first];
        for source in self.checker.sources() {
            let i = source.index();
            let rgb = theme.card(source_card(source));
            let label = source_label(source);
            match counts[i] {
                Some(n) => groups.push(vec![
                    bold(rgb, n.to_string()),
                    Span::styled(format!(" {label}"), Style::new().fg(color(rgb))),
                ]),
                None => {
                    let state = match checks[i].as_ref().map(|c| &c.outcome) {
                        Some(Outcome::Failed(_)) => "failed",
                        Some(Outcome::Unavailable(_)) => "n/a",
                        _ => "…",
                    };
                    groups.push(vec![Span::styled(
                        format!("{label} {state}"),
                        Style::new().fg(color(rgb)),
                    )]);
                }
            }
        }
        // Naming failed checks can make this too long for one line, so it wraps.
        let mut lines = flow(
            Vec::new(),
            groups,
            word(theme, " · "),
            0,
            usize::from(width),
        );

        // Line 2: when, from the oldest answer, and whether checks are running.
        let oldest = checks.iter().flatten().map(|c| c.checked_at).min();
        let mut when = vec![word(theme, "Checked ")];
        match oldest {
            Some(t) => when.push(number(theme, since(t))),
            None => when.push(word(theme, "not yet")),
        }
        if any_running {
            when.push(Span::styled(
                " · checking now…",
                Style::new().fg(color(look.card)),
            ));
        }
        when.push(word(theme, " · rechecks hourly, r checks now"));
        lines.push(Line::from(when));

        // Line 3: the last full system upgrade, where that's on record.
        let log = self.checker.log();
        let manager = self.checker.manager.filter(|m| m.logs_upgrades());
        let recorded = log.as_ref().is_none_or(|l| l.upgrades);
        let mut upgrade = vec![word(theme, "Last full upgrade ")];
        match log.as_ref().and_then(|l| l.last_full.clone()) {
            Some((date, time)) => {
                upgrade.push(number(theme, ago(date, today())));
                upgrade.push(word(theme, format!(" at {time}")));
            }
            None if log.is_none() => upgrade.push(word(theme, "…")),
            None => {
                let log = manager.map_or("the log", Manager::log_name);
                upgrade.push(word(theme, format!("not in {log}")));
            }
        }
        if manager.is_some() && recorded {
            lines.push(Line::from(upgrade));
        }

        // Line 4: a reboot is health, so it's in the warning colour.
        if let Some(why) = self.checker.reboot.borrow().as_ref() {
            lines.push(Line::from(vec![
                bold(theme.warn, "Reboot needed"),
                word(theme, format!(": {why}")),
            ]));
        }
        lines.push(word_line(
            theme,
            "Report only: tuxforge never installs anything.",
            width,
        ));
        lines
    }
}

/// A muted line, cut to `width`.
fn word_line(theme: &Theme, text: &str, width: u16) -> Line<'static> {
    muted(theme, crate::widgets::truncate(text, usize::from(width)))
}

impl Panel for StatusPanel {
    fn title(&self) -> &str {
        "Status"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Pending)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), card_width(available));
        sized(lines.len(), true)
    }

    fn refresh(&mut self) {
        self.checker.refresh();
    }

    fn tick(&mut self) {
        self.checker.tick();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// One card per source.
// ---------------------------------------------------------------------------------------

/// The pending updates from one source, each "name old → new".
pub struct SourcePanel {
    /// Which source.
    source: Source,
    /// The shared checks.
    checker: Checker,
}

impl SourcePanel {
    /// A card for `source` over `checker`.
    pub fn new(source: Source, checker: Checker) -> SourcePanel {
        SourcePanel { source, checker }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let running = self.checker.running(self.source);
        let Some(check) = self.checker.current(self.source) else {
            return vec![muted(
                theme,
                if running {
                    "Checking…"
                } else {
                    "Not checked yet"
                },
            )];
        };
        // The heading: count or state, then when.
        let mut head = vec![match &check.outcome {
            Outcome::Updates(list) if list.is_empty() => vec![bold(theme.ok, "Up to date")],
            Outcome::Updates(list) => vec![
                number(theme, list.len().to_string()),
                word(
                    theme,
                    if list.len() == 1 {
                        " update"
                    } else {
                        " updates"
                    },
                ),
            ],
            Outcome::Unavailable(why) => {
                let mut lines = note(theme, &format!("not available: {why}"), width);
                // Where installing one package is all it takes, say how.
                if let Some(manager) = self.checker.manager
                    && let Some(package) = self.source.provider(manager)
                {
                    lines.push(muted(theme, "To install it, run:"));
                    lines.push(Line::styled(
                        format!("  {}", manager.install_command(package)),
                        Style::new().fg(color(theme.fg)),
                    ));
                }
                return lines;
            }
            Outcome::Failed(_) => vec![bold(theme.danger, "Check failed")],
        }];
        head.push(vec![word(
            theme,
            format!("checked {}", since(check.checked_at)),
        )]);
        if running {
            head.push(vec![Span::styled(
                "checking…",
                Style::new().fg(color(look.card)),
            )]);
        }
        let mut lines = flow(Vec::new(), head, word(theme, " · "), 0, usize::from(width));
        // Why it failed can be a long message, so it gets lines of its own.
        if let Outcome::Failed(why) = &check.outcome {
            lines.extend(note(theme, why, width));
        }
        if let Outcome::Updates(list) = &check.outcome
            && !list.is_empty()
        {
            list_with_search(look, &mut lines, entries(list, search), search, width);
        }
        lines
    }
}

/// Updates as list entries: the name, and "old → new" (or just the new version).
fn entries(list: &[Update], search: &str) -> Vec<Entry> {
    list.iter()
        .filter_map(|u| {
            let hit = sw::find(&u.name, search);
            (search.is_empty() || hit.is_some()).then(|| Entry {
                name: u.name.clone(),
                hit,
                detail: match &u.old {
                    Some(old) => format!("{old} → {}", u.new),
                    None => format!("→ {}", u.new),
                },
                // Where both versions don't fit, the new one matters.
                short: format!("→ {}", u.new),
                dim: false,
            })
        })
        .collect()
}

impl Panel for SourcePanel {
    fn title(&self) -> &str {
        match self.source {
            Source::Repo => "Repo updates",
            Source::Aur => "AUR updates",
            Source::Flatpak => "Flatpak updates",
            Source::Firmware => "Firmware",
        }
    }

    fn applies(&self) -> bool {
        self.checker.applies(self.source)
    }

    fn card(&self) -> Option<Card> {
        Some(source_card(self.source))
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        // The repo list can be long, so it gets a full-width card with columns.
        let wide = self.source == Source::Repo;
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), wide)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Upgrade history.
// ---------------------------------------------------------------------------------------

/// Packages upgraded per week as a braille bar chart, and the latest upgrades. A fill card:
/// it takes the spare height and is hidden first in small windows.
pub struct HistoryPanel {
    /// The shared checks (which also hold pacman's log).
    checker: Checker,
}

impl HistoryPanel {
    /// An upgrade-history panel over `checker`.
    pub fn new(checker: Checker) -> HistoryPanel {
        HistoryPanel { checker }
    }

    /// The panel's text in `width` × `height`, as of `today`.
    fn lines(
        &self,
        look: Look,
        search: &str,
        width: u16,
        height: u16,
        today: (i32, u32, u32),
    ) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(log) = self.checker.log() else {
            return vec![muted(theme, "Reading the upgrade history…")];
        };
        if log.per_day.is_empty() {
            let log = self.checker.manager.map_or("the log", Manager::log_name);
            return vec![muted(theme, format!("No upgrades in {log}"))];
        }
        let height = usize::from(height);
        let Some(now) = day_number(today) else {
            return Vec::new();
        };

        // Upgrades per week, the newest week (the last 7 days) on the right.
        let weeks = (usize::from(width) / 3).clamp(4, MAX_WEEKS);
        let mut counts = vec![0usize; weeks];
        for &(day, n) in &log.per_day {
            let back = usize::try_from((now - day) / 7).unwrap_or(usize::MAX);
            if back < weeks {
                counts[weeks - 1 - back] += n;
            }
        }
        let total: usize = counts.iter().sum();
        let span = format!("upgrades in {weeks} weeks");
        let mut lines = summary(
            theme,
            &[
                (total.to_string(), span.as_str()),
                (counts[weeks - 1].to_string(), "in the last 7 days"),
            ],
            width,
        );

        // The list first, so rows it doesn't need go to the chart.
        let rest = height.saturating_sub(lines.len());
        let recent_rows = if rest >= 8 {
            ((rest - 5) / 2).min(RECENT)
        } else {
            0
        };
        let list = if recent_rows > 0 {
            recent(look, &log.recent, search, today, recent_rows, width)
        } else {
            Vec::new()
        };
        let list_rows = if list.is_empty() { 0 } else { list.len() + 2 };
        let chart_rows = rest.saturating_sub(1 + list_rows);
        if chart_rows > 0 {
            let (samples, _) = month_columns(&counts, usize::from(width));
            lines.extend(crate::graph::braille(
                theme,
                look.card,
                &samples,
                counts.iter().copied().max().unwrap_or(1).max(1) as f64,
                width,
                chart_rows as u16,
            ));
            // Ends of the time axis.
            let left = format!("{weeks} weeks ago");
            let right = "this week";
            let gap = usize::from(width).saturating_sub(left.len() + right.len());
            lines.push(muted(theme, format!("{left}{}{right}", " ".repeat(gap))));
        }
        if !list.is_empty() {
            lines.push(Line::default());
            lines.push(muted(theme, "Recently upgraded"));
            lines.extend(list);
        }
        lines
    }
}

/// A date as a day count, for differences in days.
fn day_number((y, m, d): (i32, u32, u32)) -> Option<i64> {
    use chrono::NaiveDate;
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    let epoch = NaiveDate::from_ymd_opt(1970, 1, 1)?;
    Some((date - epoch).num_days())
}

/// The latest upgrades (`recent`, newest first, each package once): "name new · when".
fn recent(
    look: Look,
    recent: &[Upgrade],
    search: &str,
    today: (i32, u32, u32),
    rows: usize,
    width: u16,
) -> Vec<Line<'static>> {
    let entries: Vec<Entry> = recent
        .iter()
        .filter_map(|u| {
            let hit = sw::find(&u.name, search);
            (search.is_empty() || hit.is_some()).then(|| Entry {
                name: u.name.clone(),
                hit,
                detail: format!("{} · {}", u.new, ago(u.date, today)),
                short: u.new.clone(),
                dim: false,
            })
        })
        .take(rows * 4)
        .collect();
    if entries.is_empty() {
        return vec![matches_line(look, 0, search)];
    }
    columns(look, &entries, width, rows).0
}

impl Panel for HistoryPanel {
    fn title(&self) -> &str {
        "Upgrade history"
    }

    /// Where upgrades are on record.
    fn applies(&self) -> bool {
        self.checker.manager.is_some_and(Manager::logs_upgrades)
            && self.checker.log().is_none_or(|log| log.upgrades)
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Upgrades)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size {
            height: 7,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width, area.height, today());
        frame.render_widget(Paragraph::new(lines), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// An update for tests.
    fn update(name: &str) -> Update {
        Update {
            name: name.into(),
            old: Some("1.0-1".into()),
            new: "1.1-1".into(),
        }
    }

    /// An offline checker with answers checked a minute ago: two repo updates, AUR up to
    /// date, Flatpak failed, firmware unavailable.
    fn checker() -> Checker {
        let at = updates::now() - 60;
        let check = |outcome| {
            Some(Check {
                checked_at: at,
                outcome,
            })
        };
        Checker::with(
            [
                check(Outcome::Updates(vec![update("brave-bin"), update("vim")])),
                check(Outcome::Updates(Vec::new())),
                check(Outcome::Failed("no network".into())),
                check(Outcome::Unavailable("fwupd isn't installed".into())),
            ],
            true,
        )
    }

    #[test]
    fn status_totals_every_source() {
        let t = text(&StatusPanel::new(checker()).lines(Look::for_measuring(), 120));
        assert!(
            t.starts_with("2 updates pending · 2 repo · 0 AUR · Flatpak failed · firmware n/a"),
            "{t}"
        );
        assert!(t.contains("Checked 1 min ago"), "{t}");
        assert!(t.contains("never installs"), "{t}");
    }

    #[test]
    fn a_failed_check_is_never_up_to_date() {
        // Every mix of failed checks, with nothing pending from the rest.
        for mask in 0..16usize {
            let cached = Source::ALL.map(|s| {
                Some(Check {
                    checked_at: updates::now() - 60,
                    outcome: if mask & (1 << s.index()) != 0 {
                        Outcome::Failed("no network".into())
                    } else {
                        Outcome::Updates(Vec::new())
                    },
                })
            });
            let panel = StatusPanel::new(Checker::with(cached, true));
            // 76 columns is about what the card has in an 80-column window.
            let lines = panel.lines(Look::for_measuring(), 76);
            assert!(lines.iter().all(|l| l.width() <= 76), "{}", text(&lines));
            let t = text(&lines);
            assert_eq!(t.contains("Up to date"), mask == 0, "{t}");
            assert_eq!(t.contains("Can't confirm"), mask != 0, "{t}");
            // The headline names exactly the failed checks.
            let headline = t.split(" · ").next().unwrap_or("");
            for s in Source::ALL {
                let failed = mask & (1 << s.index()) != 0;
                assert_eq!(headline.contains(source_label(s)), failed, "{t}");
            }
        }
        assert_eq!(
            cannot_confirm(&["repo", "AUR", "Flatpak"]),
            "Can't confirm: repo, AUR and Flatpak checks failed"
        );
    }

    /// `checker()` on a system with `manager`, where only `sources` apply.
    fn checker_on(manager: Manager, sources: &[Source]) -> Checker {
        let c = Checker {
            manager: Some(manager),
            ..checker()
        };
        c.applies.set(Source::ALL.map(|s| sources.contains(&s)));
        c
    }

    #[test]
    fn sources_that_dont_apply_are_hidden_everywhere() {
        let c = checker_on(Manager::Apt, &[Source::Repo, Source::Firmware]);
        let shown = |s| SourcePanel::new(s, c.clone()).applies();
        assert_eq!(Source::ALL.map(shown), [true, false, false, true]);
        // Not on the Status line either: Flatpak's old failure no longer matters.
        let t = text(&StatusPanel::new(c.clone()).lines(Look::for_measuring(), 120));
        assert!(
            t.starts_with("2 updates pending · 2 repo · firmware n/a\n"),
            "{t}"
        );
        // Without fwupd the Firmware card stays, and says how to install it.
        let t = text(&SourcePanel::new(Source::Firmware, c).lines(Look::for_measuring(), "", 60));
        assert!(t.contains("sudo apt install fwupd"), "{t}");
        // With nothing able to answer, it doesn't claim to be up to date.
        let c = checker_on(Manager::Apt, &[Source::Firmware]);
        let t = text(&StatusPanel::new(c).lines(Look::for_measuring(), 120));
        assert!(t.starts_with("Nothing to check updates with"), "{t}");
    }

    #[test]
    fn upgrade_history_hides_where_upgrades_arent_on_record() {
        let c = checker_on(Manager::Zypper, &[Source::Repo]);
        assert!(!HistoryPanel::new(c.clone()).applies());
        let t = text(&StatusPanel::new(c).lines(Look::for_measuring(), 120));
        assert!(!t.contains("Last full upgrade"), "{t}");
        assert!(HistoryPanel::new(checker_on(Manager::Apt, &[])).applies());
    }

    #[test]
    fn source_cards_show_updates_states_and_search() {
        let look = Look::for_measuring();
        let c = checker();
        let repo = text(&SourcePanel::new(Source::Repo, c.clone()).lines(look, "", 100));
        assert!(repo.contains("2 updates · checked 1 min ago"), "{repo}");
        assert!(repo.contains("brave-bin 1.0-1 → 1.1-1"), "{repo}");
        let found = text(&SourcePanel::new(Source::Repo, c.clone()).lines(look, "vim", 100));
        assert!(
            found.contains("1 match") && !found.contains("brave"),
            "{found}"
        );
        let aur = text(&SourcePanel::new(Source::Aur, c.clone()).lines(look, "", 40));
        assert!(aur.starts_with("Up to date"), "{aur}");
        let flatpak = text(&SourcePanel::new(Source::Flatpak, c.clone()).lines(look, "", 60));
        assert!(
            flatpak.contains("Check failed · checked 1 min ago\nno network"),
            "{flatpak}"
        );
        let firmware = text(&SourcePanel::new(Source::Firmware, c).lines(look, "", 60));
        assert!(
            firmware.contains(
                "not available: fwupd isn't installed\nTo install it, run:\n  sudo pacman -S fwupd"
            ),
            "{firmware}"
        );
    }

    #[test]
    fn a_narrow_list_keeps_names_and_new_versions_whole() {
        let look = Look::for_measuring();
        let list = [Update {
            name: "limine-mkinitcpio-hook".into(),
            old: Some("1.41.1-1".into()),
            new: "1.41.2-1".into(),
        }];
        let at = |width| text(&columns(look, &entries(&list, ""), width, 9).0);
        assert_eq!(at(60), "limine-mkinitcpio-hook 1.41.1-1 → 1.41.2-1\n");
        assert_eq!(at(36), "limine-mkinitcpio-hook → 1.41.2-1\n");
    }

    #[test]
    fn up_to_date_is_green_and_failure_red() {
        let theme = &crate::theme::THEMES[0];
        let look = Look {
            theme,
            card: theme.card(Card::AurUpdates),
        };
        // The first span with text (the line may start with an empty indent).
        let first = |lines: &[Line<'static>]| {
            lines[0]
                .spans
                .iter()
                .find(|s| !s.content.is_empty())
                .and_then(|s| s.style.fg)
        };
        let lines = SourcePanel::new(Source::Aur, checker()).lines(look, "", 40);
        assert_eq!(first(&lines), Some(color(theme.ok)));
        let lines = SourcePanel::new(Source::Flatpak, checker()).lines(look, "", 60);
        assert_eq!(first(&lines), Some(color(theme.danger)));
    }

    #[test]
    fn upgrade_history_counts_weeks() {
        let c = checker();
        c.log.start(|| {
            Arc::new(LogInfo::new(History {
                upgrades: vec![
                    Upgrade {
                        date: (2026, 12, 1),
                        name: "old".into(),
                        old: "1".into(),
                        new: "2".into(),
                    },
                    Upgrade {
                        date: (2026, 12, 22),
                        name: "vim".into(),
                        old: "1".into(),
                        new: "2".into(),
                    },
                ],
                last_full: Some(((2026, 12, 22), "09:00".into())),
                ..History::default()
            }))
        });
        c.log.wait_briefly(Duration::from_secs(2));
        let panel = HistoryPanel::new(c);
        let lines = panel.lines(Look::for_measuring(), "", 60, 14, (2026, 12, 23));
        let t = text(&lines);
        assert!(
            t.starts_with("2 upgrades in 20 weeks · 1 in the last 7 days"),
            "{t}"
        );
        assert!(t.contains("20 weeks ago") && t.contains("this week"), "{t}");
        assert!(t.contains("vim 2 · yesterday"), "{t}");
        assert_eq!(lines.len(), 14, "{t}");
    }

    #[test]
    fn ages_read_naturally() {
        let now = updates::now();
        assert_eq!(since(now), "just now");
        assert_eq!(since(now - 300), "5 min ago");
        assert_eq!(since(now - 7200), "2 h ago");
        assert_eq!(since(now - 86_400), "1 day ago");
    }
}
