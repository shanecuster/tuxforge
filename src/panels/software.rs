//! The Software view's panels: Kernel, Repo packages, foreign packages, Flatpaks and
//! AppImages.
//!
//! They all read one [`Software`] snapshot, loaded by a single background task they share
//! (reading ~2,000 package entries and running the package manager and `flatpak list` takes a few
//! hundred milliseconds, too long for the screen to wait). It is read when the view is
//! first opened and again on `r`.
//!
//! **Search:** with a `/` search, each card lists only the entries whose name contains the
//! text (ignoring case), with the matching part highlighted, and the Repo card searches
//! every package rather than just the explicitly installed ones. Cards shrink to their
//! matches.
//!
//! **Colours** follow the Hardware view: each card has its own colour for its border,
//! title, names and the repo bar's gradient; counts and sizes are bright; versions and
//! notes are muted. Packages installed only as dependencies are shown in a dimmer shade of
//! the card colour.

use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::facts::format_bytes;
use crate::mounts::display_point;
use crate::panel::{Ctx, Panel, Size, card_width};
use crate::privacy;
use crate::sw::kernel;
use crate::sw::manager::{self, Install, Manager, Package};
use crate::sw::{self, Software};
use crate::theme::{Card, Rgb, Theme, color};
use crate::widgets::{self, Look};

use super::lists::*;

/// How long the first visit waits for the data, so the first frame is usually complete.
/// Slower machines just show "Reading…" for a moment.
const FIRST_WAIT: std::time::Duration = std::time::Duration::from_millis(400);

/// The shared loader: one task, cloned into each of the panels.
#[derive(Clone, Default)]
pub struct Loader {
    /// The background job and its last result. The result sits behind an `Arc` because
    /// every draw asks each card for it several times; sharing it is free, while copying
    /// ~2,000 packages each time would cost CPU every second for nothing.
    task: Task<Arc<Software>>,
    /// The system's package manager.
    manager: Option<Manager>,
}

impl Loader {
    /// A loader that hasn't read anything yet.
    pub fn new() -> Loader {
        Loader {
            task: Task::new(),
            manager: Manager::current(),
        }
    }

    /// Starts a fresh read (unless one is running) and waits briefly for it. Every panel
    /// calls this on refresh; only the first call of a round starts the job, and the
    /// others find it running or already done.
    fn refresh(&self) {
        let fresh = self.task.age().is_some_and(|age| age < FIRST_WAIT);
        if !fresh {
            self.task.start(|| Arc::new(sw::load()));
        }
        self.task.wait_briefly(FIRST_WAIT);
    }

    /// The last snapshot, or `None` before the first read finishes.
    fn value(&self) -> Option<Arc<Software>> {
        self.task.value()
    }
}

/// What a card shows while the first read is still running, or when its tool is missing.
fn waiting(theme: &Theme, loader: &Loader) -> Vec<Line<'static>> {
    if loader.task.running_for().is_some() {
        vec![muted(theme, "Reading…")]
    } else {
        vec![muted(theme, "not available")]
    }
}

/// Packages as list entries, versions as details. With a search, only matches.
fn package_entries<'a>(list: impl Iterator<Item = &'a Package>, search: &str) -> Vec<Entry> {
    list.filter_map(|p| {
        let hit = sw::find(&p.name, search);
        (search.is_empty() || hit.is_some()).then(|| Entry {
            name: p.name.clone(),
            hit,
            detail: p.version.clone(),
            short: String::new(),
            dim: !p.explicit,
        })
    })
    .collect()
}

// ---------------------------------------------------------------------------------------
// Kernel.
// ---------------------------------------------------------------------------------------

/// Width of the Kernel card's label column ("Installed").
const KERNEL_LABEL: usize = 9;

/// The running and installed kernels, the scheduler and the boot parameters, with a
/// warning when an upgrade has replaced the running kernel.
pub struct KernelPanel {
    /// The shared loader.
    loader: Loader,
    /// The loaded sched_ext scheduler, if any. Live: one can start or stop at any time.
    sched_ext: Option<String>,
    /// Why a reboot is needed, if one is, as on the Updates view. Live.
    reboot: Option<String>,
}

impl KernelPanel {
    /// A kernel panel reading from `loader`.
    pub fn new(loader: Loader) -> KernelPanel {
        KernelPanel {
            loader,
            sched_ext: None,
            reboot: None,
        }
    }

    /// The panel's text at `width` columns. `screenshot` hides disk IDs in the boot
    /// parameters.
    fn lines(&self, look: Look, screenshot: bool, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(software) = self.loader.value() else {
            return waiting(theme, &self.loader);
        };
        let k = &software.kernel;
        let mut lines = Vec::new();
        if let Some(why) = &self.reboot {
            lines.push(Line::from(vec![
                bold(theme.warn, "Reboot needed"),
                word(theme, format!(" · {why}")),
            ]));
        }
        // One label with its facts wrapped after it; no facts reads "not available".
        let mut row = |label: &str, mut items: Vec<Vec<Span<'static>>>, separator: &str| {
            if items.is_empty() {
                items.push(vec![word(theme, "not available")]);
            }
            lines.extend(widgets::flow(
                vec![bold(look.card, format!("{label:<KERNEL_LABEL$}  "))],
                items,
                word(theme, separator),
                KERNEL_LABEL + 2,
                usize::from(width),
            ));
        };

        let mut items = Vec::new();
        if let Some(release) = &k.running {
            items.push(vec![number(theme, release.clone())]);
            if let Some(day) = k.built {
                items.push(vec![word(
                    theme,
                    format!("built {}", day.format("%b %-d %Y")),
                )]);
            }
            if let Some(compiler) = &k.options.compiler {
                items.push(vec![word(theme, compiler.clone())]);
            }
            if self.reboot.is_none() {
                items.push(vec![word(theme, "no reboot needed")]);
            }
        }
        row("Running", items, " · ");

        let items = k
            .installed
            .iter()
            .map(|i| {
                let mut spans = match (&i.package, &i.version) {
                    (Some(package), Some(version)) => vec![
                        Span::styled(package.clone(), Style::new().fg(color(theme.fg))),
                        word(theme, format!(" {version}")),
                    ],
                    _ => vec![Span::styled(
                        i.release.clone(),
                        Style::new().fg(color(theme.fg)),
                    )],
                };
                if Some(&i.release) == k.running.as_ref() {
                    spans.push(word(theme, " (running)"));
                }
                spans
            })
            .collect();
        row("Installed", items, " · ");

        let mut items = Vec::new();
        let own = kernel::default_scheduler(k);
        if let Some(name) = &self.sched_ext {
            items.push(vec![
                number(theme, name.clone()),
                word(theme, " (sched_ext)"),
            ]);
        } else if let Some(own) = own {
            items.push(vec![number(theme, own), word(theme, " (kernel default)")]);
            if k.options.sched_ext {
                items.push(vec![word(theme, "sched_ext off")]);
            }
        }
        if let Some(mode) = kernel::preemption(k) {
            items.push(vec![word(theme, format!("{mode} preemption"))]);
        }
        if let Some(hz) = k.options.hz {
            items.push(vec![word(theme, format!("{hz} Hz tick"))]);
        }
        row("Scheduler", items, " · ");

        let items = k
            .parameters
            .iter()
            .map(|p| {
                vec![Span::styled(
                    privacy::boot_parameter(p, screenshot).into_owned(),
                    Style::new().fg(color(theme.fg)),
                )]
            })
            .collect();
        row("Boot", items, "  ");
        lines
    }

    /// Re-reads the live parts: a few tiny `/sys` files and one folder check.
    fn sample(&mut self) {
        self.sched_ext = kernel::sched_ext();
        self.reboot = crate::updates::reboot_needed();
    }
}

impl Panel for KernelPanel {
    fn title(&self) -> &str {
        "Kernel"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Kernel)
    }

    fn size(&self, available: Rect, _search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), false, card_width(available));
        sized(lines.len(), true)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
        self.sample();
    }

    fn tick(&mut self) {
        self.sample();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.screenshot, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Repo packages.
// ---------------------------------------------------------------------------------------

/// Packages from the distro's repos: counts, a bar of how they split between repos, and
/// the explicitly installed ones (or every match while searching).
pub struct RepoPanel {
    /// The shared loader.
    loader: Loader,
}

impl RepoPanel {
    /// A repo panel reading from `loader`.
    pub fn new(loader: Loader) -> RepoPanel {
        RepoPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let software = self.loader.value();
        let Some(packages) = software.as_ref().and_then(|s| s.packages.as_ref()) else {
            let mut lines = waiting(theme, &self.loader);
            if self.loader.task.running_for().is_none() {
                lines.extend(note(
                    theme,
                    "The installed packages couldn't be read.",
                    width,
                ));
            }
            return lines;
        };
        let repo: Vec<&Package> = packages.iter().filter(|p| p.repo.is_some()).collect();
        let explicit = repo.iter().filter(|p| p.explicit).count();
        let size: u64 = repo.iter().map(|p| p.size).sum();

        let mut lines = summary(
            theme,
            &[
                (repo.len().to_string(), "packages"),
                (explicit.to_string(), "explicit"),
                ((repo.len() - explicit).to_string(), "as dependencies"),
                (format_bytes(size), "installed"),
            ],
            width,
        );

        // How the packages split between repos, as one bar with a legend.
        let counts = manager::repo_counts(packages);
        lines.push(repo_bar(look, &counts, width));
        let legend = counts
            .iter()
            .enumerate()
            .map(|(i, (name, n))| {
                let shade = repo_shade(look, i, counts.len());
                vec![
                    Span::styled("■ ", Style::new().fg(color(shade))),
                    Span::styled(name.clone(), Style::new().fg(color(theme.fg))),
                    Span::styled(
                        format!(" {n}"),
                        Style::new().fg(color(shade)).add_modifier(Modifier::BOLD),
                    ),
                ]
            })
            .collect();
        lines.extend(widgets::flow(
            Vec::new(),
            legend,
            Span::raw("   "),
            0,
            usize::from(width),
        ));
        lines.push(Line::default());

        // The list: explicit packages, or every repo package matching the search.
        let (entries, max_rows) = if search.is_empty() {
            lines.push(muted(
                theme,
                format!("Explicitly installed ({explicit}), dependencies hidden"),
            ));
            (
                package_entries(repo.iter().copied().filter(|p| p.explicit), ""),
                ROWS,
            )
        } else {
            let entries = package_entries(repo.iter().copied(), search);
            let mut line = matches_line(look, entries.len(), search);
            if !entries.is_empty() {
                line.spans
                    .push(word(theme, " · dependencies in a dimmer shade"));
            }
            lines.push(line);
            (entries, SEARCH_ROWS)
        };
        let (list, hidden) = columns(look, &entries, width, max_rows);
        lines.extend(list);
        lines.extend(more_line(theme, hidden, !search.is_empty()));
        lines
    }
}

/// The colour of the `index`th repo in the bar. Each repo gets a distinct colour: the
/// theme's six card colours first (starting with this card's own), then lighter versions
/// of them. Card colours are never the status green, yellow or red, so neither are these.
fn repo_shade(look: Look, index: usize, _count: usize) -> Rgb {
    let theme = look.theme;
    let base = theme.cards[index % theme.cards.len()];
    if index < theme.cards.len() {
        base
    } else {
        base.lerp(theme.fg, 0.45)
    }
}

/// One bar `width` columns wide split between repos by package count. Every repo with
/// packages gets at least one cell.
fn repo_bar(look: Look, counts: &[(String, usize)], width: u16) -> Line<'static> {
    let total: usize = counts.iter().map(|(_, n)| n).sum();
    let width = usize::from(width);
    if total == 0 || width == 0 {
        return Line::default();
    }
    // Cells per repo: proportional, at least one, with rounding drift taken from the
    // largest (first) repo.
    let mut cells: Vec<usize> = counts
        .iter()
        .map(|(_, n)| ((n * width) as f64 / total as f64).round().max(1.0) as usize)
        .collect();
    let used: usize = cells.iter().sum();
    if used > width {
        cells[0] = cells[0].saturating_sub(used - width);
    } else {
        cells[0] += width - used;
    }
    let spans = cells
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(i, n)| {
            Span::styled(
                "█".repeat(*n),
                Style::new().fg(color(repo_shade(look, i, counts.len()))),
            )
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

impl Panel for RepoPanel {
    fn title(&self) -> &str {
        "Repo packages"
    }

    fn applies(&self) -> bool {
        self.loader.manager.is_some()
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Repo)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), true)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Foreign packages.
// ---------------------------------------------------------------------------------------

/// Packages in no synced repo: from the AUR, or built and installed by hand.
pub struct ForeignPanel {
    /// The shared loader.
    loader: Loader,
}

impl ForeignPanel {
    /// A foreign-packages panel reading from `loader`.
    pub fn new(loader: Loader) -> ForeignPanel {
        ForeignPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let software = self.loader.value();
        let Some(packages) = software.as_ref().and_then(|s| s.packages.as_ref()) else {
            return waiting(theme, &self.loader);
        };
        let foreign: Vec<&Package> = packages.iter().filter(|p| p.repo.is_none()).collect();
        let size: u64 = foreign.iter().map(|p| p.size).sum();
        let mut lines = summary(
            theme,
            &[
                (foreign.len().to_string(), "packages"),
                (format_bytes(size), "installed"),
            ],
            width,
        );
        lines.extend(note(
            theme,
            if self.loader.manager == Some(Manager::Pacman) {
                "From the AUR or built locally"
            } else {
                "From no repo: installed by hand, or its repo was removed"
            },
            width,
        ));
        if foreign.is_empty() {
            lines.push(muted(theme, "None installed"));
            return lines;
        }
        list_with_search(
            look,
            &mut lines,
            package_entries(foreign.into_iter(), search),
            search,
            width,
        );
        lines
    }
}

impl Panel for ForeignPanel {
    fn title(&self) -> &str {
        if self.loader.manager == Some(Manager::Pacman) {
            "AUR and foreign"
        } else {
            "Foreign packages"
        }
    }

    /// Every pacman system can have AUR packages. Elsewhere, only when there are some.
    fn applies(&self) -> bool {
        self.loader.manager == Some(Manager::Pacman)
            || self.loader.value().is_some_and(|s| {
                s.packages
                    .as_ref()
                    .is_some_and(|list| list.iter().any(|p| p.repo.is_none()))
            })
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Foreign)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Flatpaks.
// ---------------------------------------------------------------------------------------

/// Installed Flatpak apps with versions, and how many runtimes support them.
pub struct FlatpakPanel {
    /// The shared loader.
    loader: Loader,
    /// Whether flatpak is installed.
    present: bool,
}

impl FlatpakPanel {
    /// A Flatpak panel reading from `loader`.
    pub fn new(loader: Loader) -> FlatpakPanel {
        FlatpakPanel {
            loader,
            present: manager::on_path("flatpak"),
        }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(software) = self.loader.value() else {
            return waiting(theme, &self.loader);
        };
        let Some(flatpaks) = &software.flatpaks else {
            return note(
                theme,
                "not available: flatpak couldn't list its apps",
                width,
            );
        };
        let size: u64 = flatpaks.apps.iter().map(|a| a.size).sum();
        let user = flatpaks
            .apps
            .iter()
            .filter(|a| a.installation == "user")
            .count();
        let mut pairs = vec![
            (flatpaks.apps.len().to_string(), "apps"),
            (flatpaks.runtimes.to_string(), "runtimes"),
            (format_bytes(size), "for apps"),
        ];
        if user > 0 {
            pairs.push((user.to_string(), "per-user"));
        }
        let mut lines = summary(theme, &pairs, width);
        if flatpaks.apps.is_empty() {
            lines.push(muted(theme, "No apps installed"));
            return lines;
        }
        // Search by display name or app ID; the highlight shows in the name when it
        // matched there.
        let entries = flatpaks
            .apps
            .iter()
            .filter_map(|a| {
                let hit = sw::find(&a.name, search);
                let matched =
                    search.is_empty() || hit.is_some() || sw::find(&a.id, search).is_some();
                matched.then(|| Entry {
                    name: a.name.clone(),
                    hit,
                    detail: a.version.clone(),
                    short: String::new(),
                    dim: false,
                })
            })
            .collect();
        list_with_search(look, &mut lines, entries, search, width);
        lines
    }
}

impl Panel for FlatpakPanel {
    fn title(&self) -> &str {
        "Flatpaks"
    }

    fn applies(&self) -> bool {
        self.present
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Flatpak)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
        self.present = manager::on_path("flatpak");
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// AppImages.
// ---------------------------------------------------------------------------------------

/// Where the AppImage search looks, for the card's note.
const APPIMAGE_PLACES: &str =
    "~/Applications, ~/AppImages, ~/.local/bin, ~/bin, ~/Downloads, ~/Desktop, /opt and launchers";

/// AppImages found on disk, with versions and the folder each is in.
pub struct AppImagePanel {
    /// The shared loader.
    loader: Loader,
}

impl AppImagePanel {
    /// An AppImage panel reading from `loader`.
    pub fn new(loader: Loader) -> AppImagePanel {
        AppImagePanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(software) = self.loader.value() else {
            return waiting(theme, &self.loader);
        };
        let found = &software.appimages;
        let size: u64 = found.iter().map(|a| a.size).sum();
        let mut lines = summary(
            theme,
            &[
                (found.len().to_string(), "found"),
                (format_bytes(size), "on disk"),
            ],
            width,
        );
        if found.is_empty() {
            lines.extend(note(theme, &format!("None in {APPIMAGE_PLACES}"), width));
            return lines;
        }
        // Detail: the version and the folder (with ~ for home, so no user name shows).
        let entries = found
            .iter()
            .filter_map(|a| {
                let hit = sw::find(&a.name, search);
                (search.is_empty() || hit.is_some()).then(|| {
                    let folder = a
                        .path
                        .parent()
                        .map(|p| display_point(&p.to_string_lossy()))
                        .unwrap_or_default();
                    let detail = match &a.version {
                        Some(v) => format!("{v} · {folder}"),
                        None => folder,
                    };
                    Entry {
                        name: a.name.clone(),
                        hit,
                        detail,
                        short: String::new(),
                        dim: false,
                    }
                })
            })
            .collect();
        list_with_search(look, &mut lines, entries, search, width);
        lines
    }
}

impl Panel for AppImagePanel {
    fn title(&self) -> &str {
        "AppImages"
    }

    fn card(&self) -> Option<Card> {
        Some(Card::AppImage)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, card_width(available));
        sized(lines.len(), false)
    }

    fn refresh(&mut self) {
        self.loader.refresh();
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Largest packages.
// ---------------------------------------------------------------------------------------

/// Most bars the Largest card draws.
const LARGEST: usize = 10;

/// The biggest installed packages (repo and foreign) as bars. A fill card: it sits under
/// the lists, takes the spare height, and is hidden first in small windows.
pub struct LargestPanel {
    /// The shared loader.
    loader: Loader,
}

impl LargestPanel {
    /// A largest-packages panel reading from `loader`.
    pub fn new(loader: Loader) -> LargestPanel {
        LargestPanel { loader }
    }

    /// The panel's text in `width` × `height`. With a search, only matching packages.
    fn lines(&self, look: Look, search: &str, width: u16, height: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let software = self.loader.value();
        let Some(packages) = software.as_ref().and_then(|s| s.packages.as_ref()) else {
            return waiting(theme, &self.loader);
        };
        let mut biggest: Vec<&Package> = packages
            .iter()
            .filter(|p| search.is_empty() || sw::find(&p.name, search).is_some())
            .collect();
        biggest.sort_by_key(|p| std::cmp::Reverse(p.size));
        biggest.truncate(LARGEST.min(usize::from(height)));
        if biggest.is_empty() {
            return vec![matches_line(look, 0, search)];
        }
        let top = biggest[0].size.max(1) as f64;
        let longest = biggest.iter().map(|p| p.name.chars().count()).max();
        let sizes: Vec<String> = biggest.iter().map(|p| format_bytes(p.size)).collect();
        let size_width = sizes.iter().map(String::len).max().unwrap_or(0);
        let name_width = widgets::bar_name_width(longest.unwrap_or(0), size_width, width);
        // Name, a space, the bar, a space, the size.
        let bar_width = usize::from(width).saturating_sub(name_width + size_width + 2);
        let highlight = Style::new()
            .fg(color(theme.bg))
            .bg(color(look.card))
            .add_modifier(Modifier::BOLD);
        biggest
            .iter()
            .zip(sizes)
            .map(|(p, size)| {
                let name = widgets::truncate(&p.name, name_width);
                let hit = sw::find(&name, search);
                let mut spans = highlighted(
                    &format!("{name:<name_width$}"),
                    hit.as_ref(),
                    Style::new().fg(color(look.card)),
                    highlight,
                );
                spans.push(Span::raw(" "));
                let bar =
                    crate::graph::bar(theme, look.card, p.size as f64 / top, bar_width as u16);
                let drawn: usize = bar.iter().map(Span::width).sum();
                spans.extend(bar);
                spans.push(Span::raw(" ".repeat(bar_width - drawn + 1)));
                spans.push(Span::styled(
                    format!("{size:>size_width$}"),
                    Style::new()
                        .fg(color(theme.fg))
                        .add_modifier(Modifier::BOLD),
                ));
                Line::from(spans)
            })
            .collect()
    }
}

impl Panel for LargestPanel {
    fn title(&self) -> &str {
        "Largest packages"
    }

    fn applies(&self) -> bool {
        self.loader.manager.is_some()
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Largest)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        // At least four bars; more as the window allows.
        Size {
            height: 6,
            wide: false,
            fill: true,
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx) {
        let lines = self.lines(ctx.look(), ctx.search, area.width, area.height);
        frame.render_widget(Paragraph::new(lines), area);
    }
}

// ---------------------------------------------------------------------------------------
// Install history.
// ---------------------------------------------------------------------------------------

/// The most months the install chart covers.
const MAX_MONTHS: usize = 24;

/// Most rows of the "recently installed" list.
const RECENT: usize = 8;

/// Packages installed per month as a braille bar chart, and the most recent installs.
/// A fill card, like Largest packages.
pub struct InstallsPanel {
    /// The shared loader.
    loader: Loader,
}

impl InstallsPanel {
    /// An install-history panel reading from `loader`.
    pub fn new(loader: Loader) -> InstallsPanel {
        InstallsPanel { loader }
    }

    /// The panel's text in `width` × `height`, as of `today` (year, month, day).
    fn lines(
        &self,
        look: Look,
        search: &str,
        width: u16,
        height: u16,
        today: (i32, u32, u32),
    ) -> Vec<Line<'static>> {
        let theme = look.theme;
        let software = self.loader.value();
        let Some(software) = software.as_ref() else {
            return waiting(theme, &self.loader);
        };
        let history = software.history.as_ref();
        let Some(history) = history.filter(|h| !h.installs.is_empty()) else {
            return vec![muted(theme, "not available: no installs on record")];
        };
        let installs = &history.installs;
        let height = usize::from(height);

        // Installs per month, from the log's first month (or 24 months back) to now.
        let month_index = |(y, m, _): (i32, u32, u32)| y * 12 + m as i32 - 1;
        let now = month_index(today);
        let first = month_index(installs[0].date).max(now - MAX_MONTHS as i32 + 1);
        let months = usize::try_from(now - first + 1).unwrap_or(1).max(1);
        let mut counts = vec![0usize; months];
        for i in installs {
            let at = month_index(i.date) - first;
            if let Ok(at) = usize::try_from(at)
                && at < months
            {
                counts[at] += 1;
            }
        }
        let this_month = counts.last().copied().unwrap_or(0);
        let (fy, fm) = (first.div_euclid(12), first.rem_euclid(12) as u32 + 1);
        // Without a log, all that's known is when each package last changed.
        let what = if history.mixed {
            "packages last changed since"
        } else {
            "installs since"
        };
        let since = format!("{what} {} {fy}", month_name(fm));
        let mut lines = summary(
            theme,
            &[
                (counts.iter().sum::<usize>().to_string(), since.as_str()),
                (this_month.to_string(), "this month"),
            ],
            width,
        );

        // Split the rest: the chart and its month labels, then the recent list when there's
        // room for at least a blank line, a heading and a row under a four-row chart.
        let rest = height.saturating_sub(lines.len());
        let recent_rows = if rest >= 4 + 1 + 3 { (rest - 5) / 2 } else { 0 }.min(RECENT);
        // The list first, so rows it doesn't need go to the chart.
        let list = if recent_rows > 0 {
            recent(look, software, installs, search, today, recent_rows, width)
        } else {
            Vec::new()
        };
        let list_rows = if list.is_empty() { 0 } else { list.len() + 2 };
        let chart_rows = rest.saturating_sub(1 + list_rows);
        if chart_rows > 0 {
            // A square-root scale, so the month the system was installed (often over a
            // thousand packages) doesn't flatten every other month to nothing.
            let (samples, starts) = month_columns(&counts, usize::from(width));
            let samples: Vec<Option<f64>> = samples.into_iter().map(|s| s.map(f64::sqrt)).collect();
            let top = (counts.iter().copied().max().unwrap_or(1).max(1) as f64).sqrt();
            lines.extend(crate::graph::braille(
                theme,
                look.card,
                &samples,
                top,
                width,
                chart_rows as u16,
            ));
            lines.push(month_labels(
                theme,
                first,
                &starts,
                &counts,
                usize::from(width),
            ));
        }

        if !list.is_empty() {
            lines.push(Line::default());
            lines.push(muted(
                theme,
                if history.mixed {
                    "Recently installed or upgraded"
                } else {
                    "Recently installed"
                },
            ));
            lines.extend(list);
        }
        lines
    }
}

/// A line of month names under the chart, each at its month's start cell with its count
/// when there's room ("Jul 1402"), skipping any that would run into the previous one.
/// January shows the year instead ("2027").
fn month_labels(
    theme: &Theme,
    first: i32,
    starts: &[usize],
    counts: &[usize],
    width: usize,
) -> Line<'static> {
    // Room per month: the distance between starts, less a space.
    let room = starts
        .get(1)
        .map_or(width, |s| s - starts[0])
        .saturating_sub(1);
    let mut text = String::new();
    for (i, &at) in starts.iter().enumerate() {
        let index = first + i as i32;
        let month = index.rem_euclid(12) as u32 + 1;
        let name = if month == 1 {
            index.div_euclid(12).to_string()
        } else {
            month_name(month).to_string()
        };
        let with_count = format!("{name} {}", counts[i]);
        let name = if with_count.len() <= room {
            with_count
        } else {
            name
        };
        let used = text.chars().count();
        // Leave a space after the previous label, and stay inside the width.
        if (at > used || used == 0) && at + name.len() <= width {
            text.push_str(&" ".repeat(at - used));
            text.push_str(&name);
        }
    }
    muted(theme, text)
}

/// "Jan" for 1, ... "Dec" for 12.
pub(crate) fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    NAMES[(month.clamp(1, 12) - 1) as usize]
}

/// The most recent installs of packages that are still installed, newest first, each once,
/// laid out in columns: name, then how long ago.
fn recent(
    look: Look,
    software: &Software,
    installs: &[Install],
    search: &str,
    today: (i32, u32, u32),
    rows: usize,
    width: u16,
) -> Vec<Line<'static>> {
    let packages = software.packages.as_deref().unwrap_or(&[]);
    let installed = |name: &str| packages.iter().find(|p| p.name == name);
    let mut seen = std::collections::HashSet::new();
    let entries: Vec<Entry> = installs
        .iter()
        .rev()
        .filter(|i| seen.insert(i.name.as_str()))
        .filter_map(|i| installed(&i.name).map(|p| (i, p)))
        .filter_map(|(i, p)| {
            let hit = sw::find(&p.name, search);
            (search.is_empty() || hit.is_some()).then(|| Entry {
                name: p.name.clone(),
                hit,
                detail: ago(i.date, today),
                short: String::new(),
                dim: !p.explicit,
            })
        })
        .take(rows * 3)
        .collect();
    if entries.is_empty() {
        return vec![matches_line(look, 0, search)];
    }
    columns(look, &entries, width, rows).0
}

/// How long ago `date` was, from `today`: "today", "yesterday", "5 days ago", "Nov 4".
pub(crate) fn ago(date: (i32, u32, u32), today: (i32, u32, u32)) -> String {
    use chrono::NaiveDate;
    let day = |(y, m, d): (i32, u32, u32)| NaiveDate::from_ymd_opt(y, m, d);
    match (day(date), day(today)) {
        (Some(then), Some(now)) => match (now - then).num_days() {
            0 => "today".into(),
            1 => "yesterday".into(),
            n @ 2..=13 => format!("{n} days ago"),
            _ if date.0 == today.0 => format!("{} {}", month_name(date.1), date.2),
            _ => format!("{} {} {}", month_name(date.1), date.2, date.0),
        },
        _ => String::new(),
    }
}

/// Today's date in local time, as (year, month, day).
pub(crate) fn today() -> (i32, u32, u32) {
    use chrono::Datelike;
    let now = chrono::Local::now().date_naive();
    (now.year(), now.month(), now.day())
}

impl Panel for InstallsPanel {
    fn title(&self) -> &str {
        "Install history"
    }

    fn applies(&self) -> bool {
        self.loader.manager.is_some()
    }

    fn card(&self) -> Option<Card> {
        Some(Card::Installs)
    }

    fn size(&self, _available: Rect, _search: &str) -> Size {
        // The summary, a three-row chart and its month labels.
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
    use crate::sw::appimage::AppImage;
    use crate::sw::flatpak::{App, Flatpaks};
    use crate::theme::THEMES;

    /// A loader already holding `software`.
    fn loaded(software: Software) -> Loader {
        let loader = Loader::new();
        loader.task.start(move || Arc::new(software));
        loader.task.wait_briefly(std::time::Duration::from_secs(2));
        loader
    }

    /// A package for tests.
    fn pkg(name: &str, repo: Option<&str>, explicit: bool) -> Package {
        Package {
            name: name.into(),
            version: "1.0-1".into(),
            description: String::new(),
            size: 1 << 20,
            explicit,
            repo: repo.map(String::from),
        }
    }

    /// A small machine: three repo packages, one foreign, one Flatpak, one AppImage.
    fn sample() -> Software {
        Software {
            packages: Some(vec![
                pkg("firefox", Some("extra"), true),
                pkg("glibc", Some("core"), false),
                pkg("vim", Some("extra"), true),
                pkg("paru", None, true),
            ]),
            flatpaks: Some(Flatpaks {
                apps: vec![App {
                    id: "org.gimp.GIMP".into(),
                    name: "GIMP".into(),
                    version: "3.0".into(),
                    origin: "flathub".into(),
                    installation: "system".into(),
                    size: 1000,
                }],
                runtimes: 4,
            }),
            appimages: vec![AppImage {
                name: "Sengi".into(),
                version: Some("1.8.0".into()),
                path: "/opt/Sengi-1.8.0.AppImage".into(),
                size: 10,
            }],
            history: Some(manager::History {
                installs: vec![
                    install((2026, 10, 3), "glibc"),
                    install((2026, 12, 1), "vim"),
                    install((2026, 12, 20), "firefox"),
                    install((2026, 12, 21), "removed-since"),
                ],
                ..manager::History::default()
            }),
            kernel: kernel::Kernel {
                running: Some("7.4.0-2-x".into()),
                built: chrono::NaiveDate::from_ymd_opt(2026, 12, 23),
                options: kernel::Options {
                    compiler: Some("clang 23.1.7".into()),
                    preemption: Some("full"),
                    hz: Some(1000),
                    sched_ext: true,
                    bore: false,
                },
                installed: vec![
                    kernel::Installed {
                        release: "7.4.0-2-x".into(),
                        package: Some("linux-x".into()),
                        version: Some("7.4.0-2".into()),
                    },
                    kernel::Installed {
                        release: "6.18.69-1-lts".into(),
                        package: None,
                        version: None,
                    },
                ],
                parameters: vec![
                    "quiet".into(),
                    "root=UUID=29003a3e-9f35-4c16-93e6-7c8df182a648".into(),
                ],
            },
        }
    }

    /// A log entry for tests.
    fn install(date: (i32, u32, u32), name: &str) -> Install {
        Install {
            date,
            name: name.into(),
        }
    }

    #[test]
    fn kernel_card_facts_and_reboot_warning() {
        let theme = &THEMES[0];
        let look = Look {
            theme,
            card: theme.card(Card::Kernel),
        };
        let mut panel = KernelPanel::new(loaded(sample()));
        let t = text(&panel.lines(look, false, 100));
        assert_eq!(
            t,
            "Running    7.4.0-2-x · built Dec 23 2026 · clang 23.1.7 · no reboot needed\n\
             Installed  linux-x 7.4.0-2 (running) · 6.18.69-1-lts\n\
             Scheduler  EEVDF (kernel default) · sched_ext off · full preemption · 1000 Hz tick\n\
             Boot       quiet  root=UUID=29003a3e-9f35-4c16-93e6-7c8df182a648\n"
        );
        // A loaded sched_ext scheduler replaces the kernel's own.
        panel.sched_ext = Some("cosmos".into());
        let t = text(&panel.lines(look, false, 100));
        assert!(t.contains("cosmos (sched_ext) · full"), "{t}");
        assert!(!t.contains("EEVDF"), "{t}");
        // The warning leads, in the warning colour.
        panel.reboot = Some("7.4.0-1-x".into());
        let lines = panel.lines(look, false, 100);
        assert_eq!(lines[0].spans[0].content, "Reboot needed");
        assert_eq!(lines[0].spans[0].style.fg, Some(color(theme.warn)));
        assert!(!text(&lines).contains("no reboot needed"));
    }

    #[test]
    fn kernel_card_hides_the_boot_uuid_in_screenshot_mode() {
        let panel = KernelPanel::new(loaded(sample()));
        let t = text(&panel.lines(Look::for_measuring(), true, 100));
        assert!(!t.contains("29003a3e"), "{t}");
        assert!(t.contains("quiet  root=UUID=••••••••"), "{t}");
    }

    #[test]
    fn largest_packages_are_bars_biggest_first() {
        let mut software = sample();
        if let Some(p) = software.packages.as_mut() {
            p[1].size = 4 << 20; // glibc is the biggest
        }
        let panel = LargestPanel::new(loaded(software));
        let lines = panel.lines(Look::for_measuring(), "", 50, 10);
        let t = text(&lines);
        assert_eq!(lines.len(), 4, "{t}");
        assert!(t.starts_with("glibc"), "{t}");
        assert!(t.lines().next().unwrap().contains("█"), "{t}");
        // Every line is exactly the card's width.
        assert!(lines.iter().all(|l| l.width() == 50), "{t}");
        // The height limits how many bars, and search filters them.
        assert_eq!(panel.lines(Look::for_measuring(), "", 50, 2).len(), 2);
        assert!(text(&panel.lines(Look::for_measuring(), "vim", 50, 10)).starts_with("vim"));
    }

    #[test]
    fn install_history_counts_months_and_lists_recent_installs() {
        let panel = InstallsPanel::new(loaded(sample()));
        let lines = panel.lines(Look::for_measuring(), "", 60, 14, (2026, 12, 23));
        let t = text(&lines);
        assert!(
            t.starts_with("4 installs since Oct 2026 · 3 this month"),
            "{t}"
        );
        assert!(
            t.contains("Oct 1") && t.contains("Nov 0") && t.contains("Dec 3"),
            "{t}"
        );
        assert!(t.contains("Recently installed"), "{t}");
        // Newest first; packages no longer installed are left out.
        assert!(t.contains("firefox 3 days ago"), "{t}");
        assert!(!t.contains("removed-since"), "{t}");
        assert_eq!(lines.len(), 14, "{t}");
        // A short card keeps just the chart.
        let short = text(&panel.lines(Look::for_measuring(), "", 60, 5, (2026, 12, 23)));
        assert!(!short.contains("Recently"), "{short}");
    }

    #[test]
    fn months_get_equal_columns_and_dates_read_naturally() {
        let (samples, starts) = month_columns(&[1, 2, 3], 6);
        assert_eq!(samples.len(), 12);
        assert_eq!(starts, vec![0, 2, 4]);
        // Four dot columns per month: three for the bar, one gap.
        assert_eq!(samples[3], None);
        assert_eq!(ago((2026, 12, 23), (2026, 12, 23)), "today");
        assert_eq!(ago((2026, 12, 22), (2026, 12, 23)), "yesterday");
        assert_eq!(ago((2026, 11, 4), (2026, 12, 23)), "Nov 4");
        assert_eq!(ago((2025, 11, 4), (2026, 12, 23)), "Nov 4 2025");
    }

    #[test]
    fn repo_colours_are_all_different() {
        let theme = &THEMES[0];
        let look = Look {
            theme,
            card: theme.card(Card::Repo),
        };
        let colours: Vec<Rgb> = (0..8).map(|i| repo_shade(look, i, 8)).collect();
        for (i, a) in colours.iter().enumerate() {
            assert!(colours[i + 1..].iter().all(|b| b != a), "{i}");
        }
        assert_eq!(colours[0], look.card);
    }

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

    #[test]
    fn foreign_packages_show_off_pacman_only_when_there_are_some() {
        let on = |manager, packages: Vec<Package>| {
            let mut loader = loaded(Software {
                packages: Some(packages),
                ..Software::default()
            });
            loader.manager = manager;
            ForeignPanel::new(loader)
        };
        let repo = || vec![pkg("bash", Some("stable"), true)];
        let mixed = || vec![pkg("bash", Some("stable"), true), pkg("mine", None, true)];
        assert!(on(Some(Manager::Pacman), repo()).applies());
        assert!(!on(Some(Manager::Apt), repo()).applies());
        let panel = on(Some(Manager::Apt), mixed());
        assert!(panel.applies());
        assert_eq!(panel.title(), "Foreign packages");
        let t = text(&panel.lines(Look::for_measuring(), "", 80));
        assert!(t.contains("From no repo") && !t.contains("AUR"), "{t}");
    }

    #[test]
    fn a_mixed_history_says_so() {
        let mut software = sample();
        software.history.as_mut().unwrap().mixed = true;
        let panel = InstallsPanel::new(loaded(software));
        let t = text(&panel.lines(Look::for_measuring(), "", 60, 16, (2026, 12, 23)));
        assert!(t.starts_with("4 packages last changed since"), "{t}");
        assert!(t.contains("Recently installed or upgraded"), "{t}");
    }

    #[test]
    fn repo_card_counts_and_lists_explicit_packages() {
        let panel = RepoPanel::new(loaded(sample()));
        let t = text(&panel.lines(Look::for_measuring(), "", 100));
        assert!(
            t.contains("3 packages · 2 explicit · 1 as dependencies"),
            "{t}"
        );
        assert!(t.contains("extra 2") && t.contains("core 1"), "{t}");
        assert!(t.contains("firefox 1.0-1") && t.contains("vim"), "{t}");
        // Dependencies and foreign packages aren't in the unsearched list.
        assert!(!t.contains("glibc 1.0") && !t.contains("paru"), "{t}");
    }

    #[test]
    fn search_filters_every_card_and_finds_dependencies() {
        let loader = loaded(sample());
        let look = Look::for_measuring();
        let repo = text(&RepoPanel::new(loader.clone()).lines(look, "LIBC", 100));
        assert!(repo.contains("1 match for \"LIBC\""), "{repo}");
        assert!(
            repo.contains("glibc") && !repo.contains("firefox"),
            "{repo}"
        );
        let foreign = text(&ForeignPanel::new(loader.clone()).lines(look, "libc", 40));
        assert!(foreign.contains("No matches"), "{foreign}");
        // Flatpaks match by app ID too.
        let flatpak = text(&FlatpakPanel::new(loader.clone()).lines(look, "org.gimp", 40));
        assert!(flatpak.contains("GIMP 3.0"), "{flatpak}");
        let appimage = text(&AppImagePanel::new(loader).lines(look, "sen", 40));
        assert!(appimage.contains("Sengi 1.8.0 · /opt"), "{appimage}");
    }

    #[test]
    fn the_match_is_highlighted_in_the_card_colour() {
        let theme = &THEMES[0];
        let look = Look {
            theme,
            card: theme.card(Card::Repo),
        };
        let lines = RepoPanel::new(loaded(sample())).lines(look, "fox", 100);
        let hit = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .find(|s| s.content == "fox")
            .expect("highlighted span");
        assert_eq!(hit.style.bg, Some(color(look.card)));
    }

    #[test]
    fn long_lists_are_capped_with_a_more_line() {
        let packages = (0..100)
            .map(|i| pkg(&format!("pkg{i:03}"), Some("extra"), true))
            .collect();
        let panel = RepoPanel::new(loaded(Software {
            packages: Some(packages),
            ..Software::default()
        }));
        let lines = panel.lines(Look::for_measuring(), "", 100);
        let t = text(&lines);
        assert!(t.contains("more · / to search"), "{t}");
        // Summary, bar, legend, blank, heading, the rows, and the "more" line.
        assert_eq!(lines.len(), 5 + ROWS + 1, "{t}");
        // Columns fill top to bottom: the second row starts with the second package.
        assert!(text(&lines[6..7]).starts_with("pkg001"), "{t}");
    }

    #[test]
    fn repo_bar_fills_the_width_and_gives_every_repo_a_cell() {
        let look = Look::for_measuring();
        let counts = vec![("big".to_string(), 1000), ("tiny".to_string(), 1)];
        let bar = repo_bar(look, &counts, 50);
        assert_eq!(bar.width(), 50);
        assert_eq!(bar.spans.len(), 2);
    }

    #[test]
    fn missing_tools_say_not_available() {
        let panel = FlatpakPanel::new(loaded(Software::default()));
        let t = text(&panel.lines(Look::for_measuring(), "", 40));
        assert!(t.contains("not available"), "{t}");
        let t =
            text(&RepoPanel::new(loaded(Software::default())).lines(Look::for_measuring(), "", 80));
        assert!(t.contains("couldn't be read"), "{t}");
    }
}
