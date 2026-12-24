//! The Insights view's panels: Backups, Failed services and Orphans, plus Boot time and
//! `.pacnew` files, which fill the spare height. (Command history has its own view.)
//!
//! Data comes from [`crate::insights`] in two background tasks shared by every card:
//! - **slow** (the package database, boot timing, a walk of `/etc`): on the first visit,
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
use crate::insights::{self, Backup, Boot, Orphan, Pacnew, Services};
use crate::panel::{Ctx, Panel, Size, card_width};
use crate::sw;
use crate::theme::{Card, Rgb, color};
use crate::widgets::{self, Look};

use super::lists::*;

/// How often the slow data (orphans, boot time, .pacnew files) is re-read while the view
/// is open.
const SLOW_EVERY: Duration = Duration::from_secs(600);

/// How often failed units and backups are re-read while the view is open.
const FAST_EVERY: Duration = Duration::from_secs(60);

/// Orphans, boot time and .pacnew files: the slow part.
#[derive(Debug, Default)]
struct Slow {
    /// Orphan packages; `None` without pacman.
    orphans: Option<Vec<Orphan>>,
    /// The last boot's timing; `None` without systemd-analyze.
    boot: Option<Boot>,
    /// `.pacnew` and `.pacsave` files under /etc, newest first.
    pacnew: Vec<Pacnew>,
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
    /// Orphans, boot time and .pacnew files.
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
                orphans: insights::orphans(),
                boot: insights::boot(),
                pacnew: insights::pacnew(),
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
            return vec![muted(
                theme,
                "not available: systemd-analyze has no boot timing",
            )];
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
            let name_width = shown
                .iter()
                .map(|(n, _)| n.chars().count())
                .max()
                .unwrap_or(0)
                .min(usize::from(width) / 2);
            let times: Vec<String> = shown.iter().map(|(_, t)| secs(*t)).collect();
            let time_width = times.iter().map(|t| t.len()).max().unwrap_or(0);
            let bar_width = usize::from(width).saturating_sub(name_width + time_width + 2);
            for ((name, t), time) in shown.iter().zip(times) {
                let mut spans = vec![Span::styled(
                    format!("{:<name_width$} ", widgets::truncate(name, name_width)),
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

    fn card(&self) -> Option<Card> {
        Some(Card::Boot)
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

// ---------------------------------------------------------------------------------------
// .pacnew files (fill card).
// ---------------------------------------------------------------------------------------

/// `.pacnew` and `.pacsave` files waiting to be merged, newest first. A fill card.
pub struct PacnewPanel {
    /// The shared loader.
    loader: Loader,
}

impl PacnewPanel {
    /// A .pacnew panel over `loader`.
    pub fn new(loader: Loader) -> PacnewPanel {
        PacnewPanel { loader }
    }

    /// The panel's text in `width` × `height`, with `search` filtering by path.
    fn lines(&self, look: Look, search: &str, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(slow) = self.loader.slow.value() else {
            return reading(theme);
        };
        let files = &slow.pacnew;
        if files.is_empty() {
            return vec![
                Line::from(bold(theme.ok, "No .pacnew or .pacsave files")),
                muted(theme, "Every config in /etc is merged"),
            ];
        }
        let pacsave = files
            .iter()
            .filter(|f| !f.path.ends_with(".pacnew"))
            .count();
        // Unmerged config is a maintenance warning, so the count is in the warning colour.
        let mut lines = vec![Line::from(vec![
            bold(theme.warn, (files.len() - pacsave).to_string()),
            word(theme, " .pacnew · "),
            bold(theme.warn, pacsave.to_string()),
            word(theme, " .pacsave · merge with pacdiff"),
        ])];
        let shown: Vec<&Pacnew> = files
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
            let age = format!(" {}", when(f.modified));
            let room = usize::from(width).saturating_sub(age.chars().count());
            let path = widgets::truncate(&f.path, room);
            let hit = sw::find(&path, search);
            let mut spans = highlighted(
                &path,
                hit.as_ref(),
                Style::new().fg(color(look.card)),
                highlight,
            );
            spans.push(word(theme, age));
            lines.push(Line::from(spans));
        }
        lines.extend(more_line(theme, shown.len() - fits, !search.is_empty()));
        lines
    }
}

impl Panel for PacnewPanel {
    fn title(&self) -> &str {
        ".pacnew files"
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
        let loader = Loader::new(&Config::default());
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
                pacnew: vec![
                    Pacnew {
                        path: "/etc/pacman.conf.pacnew".into(),
                        modified: now - 60,
                    },
                    Pacnew {
                        path: "/etc/x.pacsave".into(),
                        modified: now - 86_400 * 40,
                    },
                ],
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
        assert!(t.contains("slow.service") && t.contains("350ms"), "{t}");
        // A short card drops the services, never the stages.
        let short = text(&BootPanel::new(sample(0)).lines(Look::for_measuring(), 60, 4));
        assert!(!short.contains("slow.service"), "{short}");
        assert_eq!(secs(64.5), "1min 4.5s");
    }

    #[test]
    fn pacnew_files_with_search() {
        let panel = PacnewPanel::new(sample(now()));
        let t = text(&panel.lines(Look::for_measuring(), "", 60, 6));
        assert!(
            t.starts_with("1 .pacnew · 1 .pacsave · merge with pacdiff"),
            "{t}"
        );
        assert!(t.contains("/etc/pacman.conf.pacnew today"), "{t}");
        let found = text(&panel.lines(Look::for_measuring(), "pacman", 60, 6));
        assert!(
            found.contains("1 match") && !found.contains("x.pacsave"),
            "{found}"
        );
    }

    #[test]
    fn times_and_spans() {
        assert_eq!(span(9), "9 s");
        assert_eq!(span(15 * 3600), "15 h");
        assert_eq!(span(6 * 86_400), "6 days");
        assert!(when(now()).starts_with("today "));
    }
}
