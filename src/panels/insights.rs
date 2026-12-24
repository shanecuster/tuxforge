//! The Insights view's panels: Backups, Failed services, Orphans and Snapshots, plus Boot
//! time and `.pacnew` files, which fill the spare height. (Command history has its own
//! view.)
//!
//! Data comes from [`crate::insights`] in two background tasks shared by every card:
//! - **slow** (the package database, boot timing, a walk of `/etc`, snapshots): on the first visit,
//!   on `r`, and every 10 minutes while the view is open;
//! - **fast** (a few `systemctl` calls for failed units and backups): on the first visit,
//!   on `r`, and every minute while the view is open, since a backup or a failure can
//!   happen any time.

use std::sync::Arc;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::config::Config;
use crate::facts::format_bytes;
use crate::insights::{self, Backup, Boot, Leftover, Orphan, Services};
use crate::panel::{Ctx, Panel, Size, card_height, card_width};
use crate::snapshots::{self, Saved, Snapshot, Snapshots};
use crate::sw::{
    self,
    manager::{Leftovers, Manager},
};
use crate::theme::{Card, Rgb, color};
use crate::widgets::{self, Look};

use super::lists::*;

/// How often the slow data (orphans, boot time, .pacnew files, snapshots) is re-read while the view
/// is open.
const SLOW_EVERY: Duration = Duration::from_secs(600);

/// How often failed units and backups are re-read while the view is open.
const FAST_EVERY: Duration = Duration::from_secs(60);

/// Orphans, boot time, .pacnew files and snapshots: the slow part.
#[derive(Debug, Default)]
struct Slow {
    /// Orphan packages; `None` when the package manager couldn't say.
    orphans: Option<Vec<Orphan>>,
    /// The last boot's timing; `None` without systemd-analyze.
    boot: Option<Boot>,
    /// Leftover config files under /etc, newest first.
    leftovers: Vec<Leftover>,
    /// The saved snapshot list, or what pacman's log knows.
    snapshots: Snapshots,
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
    /// Orphans, boot time, .pacnew files and snapshots.
    slow: Task<Arc<Slow>>,
    /// Failed units and backups.
    fast: Task<Arc<Fast>>,
    /// The restic units to look up (`restic_units` in tuxforge.conf).
    units: Arc<Vec<String>>,
    /// The system's package manager.
    manager: Option<Manager>,
    /// Whether systemd runs this system.
    systemd: bool,
}

impl Loader {
    /// A loader for the units in `config`.
    pub fn new(config: &Config) -> Loader {
        Loader {
            slow: Task::new(),
            fast: Task::new(),
            units: Arc::new(config.restic_units.clone()),
            manager: Manager::current(),
            systemd: insights::systemd(),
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
        let manager = self.manager;
        self.slow.start(move || {
            Arc::new(Slow {
                orphans: manager.and_then(Manager::orphans),
                boot: insights::boot(),
                leftovers: manager
                    .map(|m| insights::leftovers(&m.leftovers()))
                    .unwrap_or_default(),
                snapshots: snapshots::load(),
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

    fn applies(&self) -> bool {
        self.loader.systemd
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Backups)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), card_width(available), now());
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
            return note(theme, "not available: systemctl not found", width);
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
        if !s.failed.is_empty() && shown.is_empty() {
            lines.push(matches_line(look, 0, search));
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
            for part in note(theme, &f.description, width.saturating_sub(2)) {
                if part.width() > 0 {
                    lines.push(muted(theme, format!("  {part}")));
                }
            }
        }
        lines
    }
}

impl Panel for FailedPanel {
    fn title(&self) -> &str {
        "Failed services"
    }

    fn applies(&self) -> bool {
        self.loader.systemd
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

/// Packages installed as dependencies that nothing needs any more.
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
            return note(
                theme,
                "not available: the package manager couldn't say",
                width,
            );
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
        let entries = orphans
            .iter()
            .filter_map(|o| {
                let hit = sw::find(&o.name, search);
                (search.is_empty() || hit.is_some()).then(|| Entry {
                    name: o.name.clone(),
                    hit,
                    detail: format_bytes(o.size),
                    short: String::new(),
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

    fn applies(&self) -> bool {
        self.loader.manager.is_some()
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
// Snapshots.
// ---------------------------------------------------------------------------------------

/// Most snapshots listed without a search.
const SNAPSHOT_ROWS: usize = 6;

/// Most lines one snapshot's description takes. snap-pac keeps them to 72 characters, which
/// is two lines at 80 columns; only a hand-typed or logged one can be longer.
const DESCRIPTION_LINES: usize = 4;

/// Snapper's snapshots, from the list you save, or failing that the ones pacman's log
/// recorded being made.
pub struct SnapshotsPanel {
    /// The shared loader.
    loader: Loader,
    /// Whether snapper was set up when the panel was made, so the card is there at once.
    set_up: bool,
}

impl SnapshotsPanel {
    /// A snapshots panel over `loader`.
    pub fn new(loader: Loader) -> SnapshotsPanel {
        SnapshotsPanel {
            loader,
            set_up: snapshots::set_up(),
        }
    }

    /// The panel's text at `width` columns, as of `now` (seconds since 1970).
    fn lines(&self, look: Look, search: &str, width: u16, now: i64) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let s = &slow.snapshots;
        if !s.configured && s.saved == Saved::Missing && s.logged.is_empty() {
            return note(theme, "not available: snapper has no root config", width);
        }
        // A note in a colour of its own.
        let note = |text: &str, rgb: Rgb| {
            note(theme, text, width)
                .into_iter()
                .map(|l| Line::styled(l.to_string(), Style::new().fg(color(rgb))))
                .collect::<Vec<_>>()
        };

        let mut lines = Vec::new();
        let ask = if let Saved::List(list, written) = &s.saved {
            let important = list.iter().filter(|s| s.important).count();
            let mut pairs = vec![(list.len().to_string(), "snapshots")];
            if important > 0 {
                pairs.push((important.to_string(), "★ important"));
            }
            lines.extend(summary(theme, &pairs, width));
            lines.extend(note(
                &format!(
                    "List saved {} ago ({})",
                    span(now - written),
                    when(*written)
                ),
                theme.muted,
            ));
            // The log shows when snapshots have been made since the list was saved.
            let newest = |list: &[Snapshot]| list.iter().map(|s| s.number).max().unwrap_or(0);
            if newest(&s.logged) > newest(list) {
                lines.extend(note(
                    &format!("Out of date: pacman.log has #{}", newest(&s.logged)),
                    theme.warn,
                ));
            }
            lines.extend(snapshot_rows(look, list, search, width));
            "To update the list, run:"
        } else {
            if s.saved == Saved::Unreadable {
                lines.extend(note("snapshots.txt isn't a snapper list", theme.warn));
            }
            if s.logged.is_empty() {
                if s.has_log {
                    lines.push(muted(theme, "None in pacman.log"));
                }
            } else {
                lines.extend(note("From pacman.log: these may no longer exist", theme.fg));
                lines.extend(snapshot_rows(look, &s.logged, search, width));
            }
            "For the full list, run:"
        };

        if let Some(limits) = &s.limits {
            let mut parts = Vec::new();
            if let Some(n) = &limits.numbered {
                parts.push(format!("Keeps up to {n}"));
            }
            if let Some(n) = &limits.important {
                parts.push(format!("{n} important"));
            }
            parts.push(format!(
                "timeline {}",
                if limits.timeline { "on" } else { "off" }
            ));
            if let Some(next) = s.next_cleanup.filter(|t| *t > now) {
                parts.push(format!("cleanup {}", when(next)));
            }
            lines.extend(widgets::flow(
                Vec::new(),
                parts.into_iter().map(|p| vec![word(theme, p)]).collect(),
                word(theme, " · "),
                0,
                usize::from(width),
            ));
        }

        lines.push(Line::default());
        lines.push(muted(theme, ask));
        lines.extend(widgets::save_command(
            look,
            s.no_cache_dir,
            snapshots::LIST_COMMAND,
            snapshots::REDIRECT,
            width,
        ));
        lines.push(muted(theme, "then press r."));
        lines
    }
}

/// Snapshots as rows, newest first: number, type, date and what it was for, which is often a
/// pacman command, so it wraps under itself rather than being cut. `search` filters by
/// number or description.
fn snapshot_rows(look: Look, list: &[Snapshot], search: &str, width: u16) -> Vec<Line<'static>> {
    let theme = look.theme;
    let mut lines = Vec::new();
    let mut found: Vec<&Snapshot> = list
        .iter()
        .filter(|s| {
            search.is_empty()
                || sw::find(&s.description, search).is_some()
                || sw::find(&format!("#{}", s.number), search).is_some()
        })
        .collect();
    found.sort_by_key(|s| std::cmp::Reverse(s.number));
    if !search.is_empty() {
        lines.push(matches_line(look, found.len(), search));
    }
    let limit = if search.is_empty() {
        SNAPSHOT_ROWS
    } else {
        SEARCH_ROWS
    };
    let shown = &found[..found.len().min(limit)];
    let date = |s: &Snapshot| s.taken.map_or_else(|| s.date.clone(), when);
    // Pad each column to its widest value, so the rows line up.
    let widest = |f: &dyn Fn(&Snapshot) -> String| {
        shown
            .iter()
            .map(|s| f(s).chars().count())
            .max()
            .unwrap_or(0)
    };
    let number_width = widest(&|s| s.number.to_string());
    let kind_width = widest(&|s| s.kind.clone());
    let date_width = widest(&date);
    let highlight = Style::new()
        .fg(color(theme.bg))
        .bg(color(look.card))
        .add_modifier(Modifier::BOLD);
    for s in shown {
        let mut spans = vec![
            bold(look.card, format!("#{:<number_width$} ", s.number)),
            word(theme, format!("{:<kind_width$} ", s.kind)),
            word(theme, format!("{:<date_width$} ", date(s))),
        ];
        if s.important {
            spans.push(number(theme, "★ "));
        }
        let used: usize = spans.iter().map(Span::width).sum();
        let room = usize::from(width).saturating_sub(used);
        for (i, text) in widgets::wrap(&s.description, room, DESCRIPTION_LINES)
            .iter()
            .enumerate()
        {
            if i > 0 {
                spans.push(Span::raw(" ".repeat(used)));
            }
            let hit = sw::find(text, search);
            spans.extend(highlighted(
                text,
                hit.as_ref(),
                Style::new().fg(color(theme.fg)),
                highlight,
            ));
            lines.push(Line::from(std::mem::take(&mut spans)));
        }
    }
    lines.extend(more_line(
        theme,
        found.len() - shown.len(),
        !search.is_empty(),
    ));
    lines
}

impl Panel for SnapshotsPanel {
    fn title(&self) -> &str {
        "Snapshots"
    }

    /// Once snapper is set up, or pacman's log shows it was.
    fn applies(&self) -> bool {
        self.set_up
            || self
                .loader
                .slow
                .value()
                .is_some_and(|slow| slow.snapshots.configured || !slow.snapshots.logged.is_empty())
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Snapshots)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        // Full width, so the commands have room and the cards beside it aren't stretched.
        let lines = self.lines(Look::for_measuring(), search, card_width(available), now());
        sized(lines.len(), true)
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width, now());
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Boot time (fill card).
// ---------------------------------------------------------------------------------------

/// How long the last boot took: a bar split into its stages (firmware, loader, kernel,
/// initrd, userspace) and the slowest services as bars, as many as fit. A fill card.
pub struct BootPanel {
    /// The shared loader.
    loader: Loader,
}

impl BootPanel {
    /// A boot-time panel over `loader`.
    pub fn new(loader: Loader) -> BootPanel {
        BootPanel { loader }
    }

    /// The panel's text in `width` × `height`.
    fn lines(&self, look: Look, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let Some(boot) = slow.boot.as_ref() else {
            return note(
                theme,
                "not available: systemd-analyze has no boot timing",
                width,
            );
        };
        let mut lines = vec![Line::from(vec![
            word(theme, "Last boot took "),
            number(theme, secs(boot.total)),
        ])];
        // The stages as one bar, each in its own colour, with a legend.
        if boot.total > 0.0 && !boot.stages.is_empty() {
            let width_cells = usize::from(width);
            let mut spans = Vec::new();
            let mut used = 0;
            for (i, (_, t)) in boot.stages.iter().enumerate() {
                let end = if i + 1 == boot.stages.len() {
                    width_cells
                } else {
                    (((used as f64) + t / boot.total * width_cells as f64).round() as usize)
                        .min(width_cells)
                };
                let cells = end
                    .saturating_sub(used)
                    .max(1)
                    .min(width_cells - used.min(width_cells));
                used += cells;
                spans.push(Span::styled(
                    "█".repeat(cells),
                    Style::new().fg(color(stage_colour(look, i))),
                ));
            }
            lines.push(Line::from(spans));
            let legend = boot
                .stages
                .iter()
                .enumerate()
                .map(|(i, (name, t))| {
                    vec![
                        Span::styled("■ ", Style::new().fg(color(stage_colour(look, i)))),
                        Span::styled(name.clone(), Style::new().fg(color(theme.fg))),
                        Span::styled(
                            format!(" {}", secs(*t)),
                            Style::new()
                                .fg(color(stage_colour(look, i)))
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]
                })
                .collect();
            lines.extend(widgets::flow(
                Vec::new(),
                legend,
                Span::raw("   "),
                0,
                width_cells,
            ));
        }
        // The slowest services, as many as fit.
        let room = usize::from(height).saturating_sub(lines.len() + 2);
        if room > 0 && !boot.slowest.is_empty() {
            lines.push(Line::default());
            lines.push(muted(theme, "Slowest services to start"));
            let shown = &boot.slowest[..room.min(boot.slowest.len())];
            let top = shown[0].1.max(0.001);
            // The heading says they're services, so the common ".service" is left off.
            let short = |name: &str| name.strip_suffix(".service").unwrap_or(name).to_string();
            let longest = shown.iter().map(|(n, _)| short(n).chars().count()).max();
            let times: Vec<String> = shown.iter().map(|(_, t)| secs(*t)).collect();
            let time_width = times.iter().map(|t| t.len()).max().unwrap_or(0);
            let name_width = widgets::bar_name_width(longest.unwrap_or(0), time_width, width);
            let bar_width = usize::from(width).saturating_sub(name_width + time_width + 2);
            for ((name, t), time) in shown.iter().zip(times) {
                let mut spans = vec![Span::styled(
                    format!(
                        "{:<name_width$} ",
                        widgets::truncate(&short(name), name_width)
                    ),
                    Style::new().fg(color(look.card)),
                )];
                let bar = crate::graph::bar(theme, look.card, t / top, bar_width as u16);
                let drawn: usize = bar.iter().map(Span::width).sum();
                spans.extend(bar);
                spans.push(Span::raw(" ".repeat(bar_width - drawn + 1)));
                spans.push(number(theme, format!("{time:>time_width$}")));
                lines.push(Line::from(spans));
            }
        }
        lines
    }
}

/// The colour of the `index`th boot stage: the theme's card colours in turn, starting
/// with this card's own. Never a status colour.
fn stage_colour(look: Look, index: usize) -> Rgb {
    let cards = look.theme.cards;
    // Start from this card's own colour so the first stage matches the card.
    let own = cards.iter().position(|c| *c == look.card).unwrap_or(0);
    cards[(own + index) % cards.len()]
}

/// Seconds as "1min 4.6s", "29.6s" or "350ms".
fn secs(t: f64) -> String {
    if t < 1.0 {
        format!("{:.0}ms", t * 1000.0)
    } else if t < 60.0 {
        format!("{t:.1}s")
    } else {
        format!("{}min {:.1}s", (t / 60.0).floor() as u64, t % 60.0)
    }
}

impl Panel for BootPanel {
    fn title(&self) -> &str {
        "Boot time"
    }

    fn applies(&self) -> bool {
        self.loader.systemd
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Boot)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        // At least the total, the bar and its whole legend; services as the height allows.
        let stages = self.lines(Look::for_measuring(), card_width(available), 0);
        Size {
            height: card_height(stages.len()).max(6),
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), area.width, area.height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Leftover config files, .pacnew and the like (fill card).
// ---------------------------------------------------------------------------------------

/// Config files the package manager left waiting to be merged, newest first. A fill card.
pub struct LeftoversPanel {
    /// The shared loader.
    loader: Loader,
}

impl LeftoversPanel {
    /// A leftovers panel over `loader`.
    pub fn new(loader: Loader) -> LeftoversPanel {
        LeftoversPanel { loader }
    }

    /// The files this system's package manager leaves.
    fn kinds(&self) -> Option<Leftovers> {
        self.loader.manager.map(Manager::leftovers)
    }

    /// The panel's text in `width` × `height`, with `search` filtering by path.
    fn lines(&self, look: Look, search: &str, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let (Some(slow), Some(kinds)) = (self.loader.slow.value(), self.kinds()) else {
            return reading(theme);
        };
        let files = &slow.leftovers;
        // The usual names of each kind, for the wording.
        let (new, old) = (kinds.new[0], kinds.old[0]);
        if files.is_empty() {
            return vec![
                Line::from(bold(theme.ok, format!("No {new} or {old} files"))),
                muted(theme, "Every config in /etc is merged"),
            ];
        }
        let kept = files.iter().filter(|f| !f.new).count();
        // Unmerged config is a maintenance warning, so the count is in the warning colour.
        // None of a kind is nothing to warn about, so a zero stays plain.
        let count = |n: usize| {
            if n > 0 {
                bold(theme.warn, n.to_string())
            } else {
                number(theme, "0")
            }
        };
        let mut lines = widgets::flow(
            Vec::new(),
            vec![
                vec![count(files.len() - kept), word(theme, format!(" {new}"))],
                vec![count(kept), word(theme, format!(" {old}"))],
                vec![word(theme, kinds.hint)],
            ],
            word(theme, " · "),
            0,
            usize::from(width),
        );
        let shown: Vec<&Leftover> = files
            .iter()
            .filter(|f| search.is_empty() || sw::find(&f.path, search).is_some())
            .collect();
        if !search.is_empty() {
            lines.push(matches_line(look, shown.len(), search));
        }
        let room = usize::from(height).saturating_sub(lines.len());
        let fits = if shown.len() > room {
            room.saturating_sub(1)
        } else {
            shown.len()
        };
        let highlight = Style::new()
            .fg(color(theme.bg))
            .bg(color(look.card))
            .add_modifier(Modifier::BOLD);
        for f in &shown[..fits] {
            let (path, age) = pacnew_row(&f.path, &when(f.modified), usize::from(width));
            let gap = usize::from(width) - path.chars().count() - age.chars().count();
            let hit = sw::find(&path, search);
            let mut spans = highlighted(
                &path,
                hit.as_ref(),
                Style::new().fg(color(look.card)),
                highlight,
            );
            spans.push(word(theme, format!("{}{age}", " ".repeat(gap))));
            lines.push(Line::from(spans));
        }
        lines.extend(more_line(theme, shown.len() - fits, !search.is_empty()));
        lines
    }
}

/// A file's path and date, made to fit `width` columns with a space between them. The file
/// name matters most: folders are left out of the path first, then the time of day, then
/// the date.
fn pacnew_row(path: &str, date: &str, width: usize) -> (String, String) {
    let day = match date.rsplit_once(' ') {
        Some((day, time)) if time.contains(':') => day,
        _ => date,
    };
    for date in [date, day, ""] {
        let taken = date.chars().count() + usize::from(!date.is_empty());
        if let Some(path) = widgets::short_path(path, width.saturating_sub(taken)) {
            return (path, date.to_string());
        }
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    (widgets::truncate(name, width), String::new())
}

impl Panel for LeftoversPanel {
    fn title(&self) -> &str {
        self.kinds().map_or("Config files", |k| k.title)
    }

    fn applies(&self) -> bool {
        self.loader.manager.is_some()
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Pacnew)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size {
            height: 5,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width, area.height);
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
        let loader = Loader {
            manager: Some(Manager::Pacman),
            ..Loader::new(&Config::default())
        };
        loader.slow.start(move || Arc::new(slow));
        loader.fast.start(move || Arc::new(fast));
        loader.slow.wait_briefly(Duration::from_secs(2));
        loader.fast.wait_briefly(Duration::from_secs(2));
        loader
    }

    /// Sample data: one failed unit, one orphan, two backups, a boot and two .pacnew files.
    fn sample(now: i64) -> Loader {
        loaded(
            Slow {
                orphans: Some(vec![Orphan {
                    name: "libold".into(),
                    size: 2 << 20,
                }]),
                boot: Some(Boot {
                    stages: vec![
                        ("firmware".into(), 10.0),
                        ("kernel".into(), 2.0),
                        ("userspace".into(), 8.0),
                    ],
                    total: 20.0,
                    slowest: vec![("slow.service".into(), 4.0), ("quick.service".into(), 0.35)],
                }),
                leftovers: vec![
                    Leftover {
                        new: true,
                        path: "/etc/pacman.conf.pacnew".into(),
                        modified: now - 60,
                    },
                    Leftover {
                        new: false,
                        path: "/etc/x.pacsave".into(),
                        modified: now - 86_400 * 40,
                    },
                ],
                snapshots: snapshots(Saved::Missing),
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
        let panel = BackupsPanel::new(sample(now));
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
    fn failed_units_and_orphans() {
        let loader = sample(0);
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
    fn boot_time_stages_and_slowest_services() {
        let lines = BootPanel::new(sample(0)).lines(Look::for_measuring(), 60, 10);
        let t = text(&lines);
        assert!(t.starts_with("Last boot took 20.0s"), "{t}");
        // The stage bar fills the width.
        assert_eq!(lines[1].width(), 60, "{t}");
        assert!(
            t.contains("firmware 10.0s") && t.contains("userspace 8.0s"),
            "{t}"
        );
        assert!(t.contains("\nslow  █") && t.contains("350ms"), "{t}");
        // A short card drops the services, never the stages.
        let short = text(&BootPanel::new(sample(0)).lines(Look::for_measuring(), 60, 4));
        assert!(!short.contains("Slowest"), "{short}");
        assert_eq!(secs(64.5), "1min 4.5s");
    }

    #[test]
    fn pacnew_files_with_search() {
        let panel = LeftoversPanel::new(sample(now()));
        let t = text(&panel.lines(Look::for_measuring(), "", 60, 6));
        assert!(
            t.starts_with("1 .pacnew · 1 .pacsave · merge with pacdiff"),
            "{t}"
        );
        // The path on the left, the date at the right edge.
        let row = t.lines().nth(1).unwrap();
        assert!(row.starts_with("/etc/pacman.conf.pacnew  "), "{t}");
        assert_eq!(row.chars().count(), 60, "{t}");
        let found = text(&panel.lines(Look::for_measuring(), "pacman", 60, 6));
        assert!(
            found.contains("1 match") && !found.contains("x.pacsave"),
            "{found}"
        );
    }

    /// Eight logged snapshots (#1 to #8), the usual limits, and `saved`.
    fn snapshots(saved: Saved) -> Snapshots {
        Snapshots {
            configured: true,
            saved,
            logged: (1..=8).map(|n| snapshot(n, "pacman -Syu")).collect(),
            limits: Some(crate::snapshots::Limits {
                numbered: Some("50".into()),
                important: Some("15".into()),
                timeline: false,
            }),
            next_cleanup: None,
            no_cache_dir: false,
            has_log: true,
        }
    }

    /// A snapshot for tests.
    fn snapshot(number: u32, description: &str) -> Snapshot {
        Snapshot {
            number,
            kind: "pre".into(),
            date: "a date".into(),
            description: description.into(),
            ..Snapshot::default()
        }
    }

    /// The Snapshots card's text for `data`.
    fn snapshots_text(data: Snapshots, search: &str, width: u16, now: i64) -> String {
        let slow = Slow {
            snapshots: data,
            ..Slow::default()
        };
        let panel = SnapshotsPanel::new(loaded(slow, Fast::default()));
        text(&panel.lines(Look::for_measuring(), search, width, now))
    }

    #[test]
    fn without_a_saved_list_the_log_is_shown_and_labelled() {
        let t = snapshots_text(snapshots(Saved::Missing), "", 70, 0);
        assert!(
            t.starts_with("From pacman.log: these may no longer exist\n#8 pre a date pacman -Syu"),
            "{t}"
        );
        assert!(t.contains("#3 ") && !t.contains("#2 "), "{t}");
        assert!(t.contains("+ 2 more"), "{t}");
        assert!(
            t.contains("Keeps up to 50 · 15 important · timeline off"),
            "{t}"
        );
        assert!(
            t.contains("\n  sudo snapper -c root list > ~/.cache/tuxforge/snapshots.txt\n"),
            "{t}"
        );
        // An empty file, as a failed sudo leaves, says so and still shows the log.
        let t = snapshots_text(snapshots(Saved::Unreadable), "", 70, 0);
        assert!(t.contains("isn't a snapper list\nFrom pacman.log"), "{t}");
    }

    #[test]
    fn a_saved_list_shows_its_age_and_the_command() {
        let now = now();
        let mut kept = snapshot(9, "by hand");
        kept.important = true;
        let list = vec![snapshot(7, "pacman -S vim"), kept];
        let data = snapshots(Saved::List(list, now - 3 * 3600));
        let t = snapshots_text(data.clone(), "", 70, now);
        assert!(
            t.starts_with("2 snapshots · 1 ★ important\nList saved 3 h ago ("),
            "{t}"
        );
        assert!(t.contains("#9 pre a date ★ by hand\n#7 "), "{t}");
        assert!(t.contains("sudo snapper -c root list >"), "{t}");
        // The log is only a fallback, and the list has everything it has.
        assert!(!t.contains("pacman.log") && !t.contains("#8"), "{t}");
        let t = snapshots_text(data, "vim", 70, now);
        assert!(t.contains("1 match") && !t.contains("by hand"), "{t}");
        // Snapshots made since the list was saved.
        let old = snapshots(Saved::List(vec![snapshot(5, "x")], now));
        let t = snapshots_text(old, "", 70, now);
        assert!(t.contains("Out of date: pacman.log has #8"), "{t}");
    }

    #[test]
    fn a_narrow_snapshots_card_splits_the_command_and_fits() {
        let t = snapshots_text(snapshots(Saved::Missing), "", 36, 0);
        assert!(
            t.contains("  sudo snapper -c root list \\\n  > ~/.cache/tuxforge/snapshots.txt\n"),
            "{t}"
        );
        assert!(t.lines().all(|l| l.chars().count() <= 36), "{t}");
        // The narrowest card drops the indent rather than cutting the command.
        let t = snapshots_text(snapshots(Saved::Missing), "", 34, 0);
        assert!(t.contains("\n > ~/.cache/tuxforge/snapshots.txt\n"), "{t}");
        assert!(t.lines().all(|l| l.chars().count() <= 34), "{t}");
    }

    #[test]
    fn long_pacman_commands_wrap_instead_of_being_cut() {
        let command = "pacman -S --needed gamescope lib32-vulkan-radeon mangohud steam-native";
        let list = Saved::List(vec![snapshot(1020, command)], 0);
        for width in [76, 60, 50] {
            let t = snapshots_text(snapshots(list.clone()), "", width, 0);
            // Joined back together, the wrapped rows hold the whole command.
            let joined = t.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(joined.contains(command), "{width}: {t}");
            assert!(
                t.lines().all(|l| l.chars().count() <= usize::from(width)),
                "{width}: {t}"
            );
        }
    }

    #[test]
    fn pacnew_rows_keep_the_file_name_and_drop_the_rest_first() {
        let path = "/etc/pacman.d/cachyos-v3-mirrorlist.pacnew";
        let row = |width| {
            let (path, date) = pacnew_row(path, "Apr 11 18:17", width);
            assert!(path.chars().count() + date.chars().count() <= width);
            (path, date)
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(row(60), pair(path, "Apr 11 18:17"));
        assert_eq!(
            row(50),
            pair("/etc/…/cachyos-v3-mirrorlist.pacnew", "Apr 11 18:17")
        );
        assert_eq!(row(36), pair("/etc/…/cachyos-v3-mirrorlist.pacnew", ""));
    }

    #[test]
    fn cards_hide_without_what_they_report_on() {
        let mut loader = sample(now());
        loader.systemd = false;
        loader.manager = None;
        assert!(!BackupsPanel::new(loader.clone()).applies());
        assert!(!FailedPanel::new(loader.clone()).applies());
        assert!(!BootPanel::new(loader.clone()).applies());
        assert!(!OrphansPanel::new(loader.clone()).applies());
        assert!(!LeftoversPanel::new(loader.clone()).applies());
        // Snapshots shows for a snapper config, or for snapshots in pacman's log.
        let snapshots = |slow| SnapshotsPanel {
            loader: loaded(slow, Fast::default()),
            set_up: false,
        };
        assert!(!snapshots(Slow::default()).applies());
        let logged = Slow {
            snapshots: self::snapshots(Saved::Missing),
            ..Slow::default()
        };
        assert!(snapshots(logged).applies());
        // The wording follows the package manager.
        loader.manager = Some(Manager::Dnf);
        let panel = LeftoversPanel::new(loader);
        assert!(panel.applies());
        assert_eq!(panel.title(), ".rpmnew files");
        let t = text(&panel.lines(Look::for_measuring(), "", 60, 6));
        assert!(t.starts_with("1 .rpmnew · 1 .rpmsave"), "{t}");
    }

    #[test]
    fn no_snapper_is_not_available() {
        let t = snapshots_text(Snapshots::default(), "", 60, 0);
        assert!(t.starts_with("not available"), "{t}");
        assert!(!t.contains("sudo"), "{t}");
    }

    #[test]
    fn times_and_spans() {
        assert_eq!(span(9), "9 s");
        assert_eq!(span(15 * 3600), "15 h");
        assert_eq!(span(6 * 86_400), "6 days");
        assert!(when(now()).starts_with("today "));
    }
}
