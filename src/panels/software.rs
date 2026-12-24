//! The Software view's panels: Repo packages, AUR and foreign, Flatpaks and AppImages.
//!
//! All four read one [`Software`] snapshot, loaded by a single background task they share
//! (reading ~2,000 package entries and running `pacman -Sl` and `flatpak list` takes a few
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

use std::ops::Range;
use std::sync::Arc;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::background::Task;
use crate::facts::format_bytes;
use crate::mounts::display_point;
use crate::panel::{CARD_CHROME, Ctx, Panel, Size, card_height, card_width};
use crate::sw::pacman::{self, Package};
use crate::sw::{self, Software};
use crate::theme::{Card, Rgb, Theme, color};
use crate::widgets::{self, Look};

/// How long the first visit waits for the data, so the first frame is usually complete.
/// Slower machines just show "Reading…" for a moment.
const FIRST_WAIT: std::time::Duration = std::time::Duration::from_millis(400);

/// List rows a card shows without a search (the rest are counted in a "+ N more" line).
const ROWS: usize = 12;

/// List rows a card shows while searching.
const SEARCH_ROWS: usize = 20;

/// Space between columns of a list.
const COLUMN_GAP: usize = 3;

/// The widest a list column gets, so long names don't make one huge column.
const MAX_COLUMN: usize = 46;

/// The narrowest a column gets when a list is squeezed into two columns (longer names and
/// versions are then cut with "…").
const MIN_COLUMN: usize = 28;

/// The shared loader: one task, cloned into each of the four panels.
#[derive(Clone, Default)]
pub struct Loader {
    /// The background job and its last result. The result sits behind an `Arc` because
    /// every draw asks each card for it several times; sharing it is free, while copying
    /// ~2,000 packages each time would cost CPU every second for nothing.
    task: Task<Arc<Software>>,
}

impl Loader {
    /// A loader that hasn't read anything yet.
    pub fn new() -> Loader {
        Loader::default()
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

// ---------------------------------------------------------------------------------------
// Shared drawing helpers.
// ---------------------------------------------------------------------------------------

/// A muted line of text.
fn muted(theme: &Theme, text: impl Into<String>) -> Line<'static> {
    Line::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// A number in bold normal text, for summary lines.
fn number(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new()
            .fg(color(theme.fg))
            .add_modifier(Modifier::BOLD),
    )
}

/// A word in muted text, for summary lines.
fn word(theme: &Theme, text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color(theme.muted)))
}

/// A summary line of (number, word) pairs: "2086 packages · 283 explicit · 9.1 GiB",
/// wrapped to `width`.
fn summary(theme: &Theme, pairs: &[(String, &str)], width: u16) -> Vec<Line<'static>> {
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
struct Entry {
    /// The name, in the card colour.
    name: String,
    /// The part of `name` the search matched, as a byte range.
    hit: Option<Range<usize>>,
    /// Text after the name, e.g. the version.
    detail: String,
    /// A dimmer name: installed only as a dependency.
    dim: bool,
}

impl Entry {
    /// Columns the entry needs: name, a space, detail.
    fn width(&self) -> usize {
        let detail = self.detail.chars().count();
        self.name.chars().count() + if detail > 0 { 1 + detail } else { 0 }
    }
}

/// `text` as spans in `base` style, with the `hit` range in `highlight` style.
fn highlighted(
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
fn columns(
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
            let detail = if entry.detail.is_empty() || room == 0 {
                String::new()
            } else {
                format!(" {}", widgets::truncate(&entry.detail, room))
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
fn more_line(theme: &Theme, hidden: usize, searching: bool) -> Option<Line<'static>> {
    (hidden > 0).then(|| {
        let hint = if searching { "" } else { " · / to search" };
        muted(theme, format!("+ {hidden} more{hint}"))
    })
}

/// What a card shows while the first read is still running, or when its tool is missing.
fn waiting(theme: &Theme, loader: &Loader) -> Vec<Line<'static>> {
    if loader.task.running_for().is_some() {
        vec![muted(theme, "Reading…")]
    } else {
        vec![muted(theme, "not available")]
    }
}

/// The search line for a card: "3 matches for "fire"" or "No matches for "fire"".
fn matches_line(look: Look, found: usize, search: &str) -> Line<'static> {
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

/// Packages as list entries, versions as details. With a search, only matches.
fn package_entries<'a>(list: impl Iterator<Item = &'a Package>, search: &str) -> Vec<Entry> {
    list.filter_map(|p| {
        let hit = sw::find(&p.name, search);
        (search.is_empty() || hit.is_some()).then(|| Entry {
            name: p.name.clone(),
            hit,
            detail: p.version.clone(),
            dim: !p.explicit,
        })
    })
    .collect()
}

/// A card's height for `lines` lines, and whether it is wide.
fn sized(lines: usize, wide: bool) -> Size {
    Size {
        height: card_height(lines),
        wide,
    }
}

/// The inside width of a wide card in `available`.
fn wide_width(available: Rect) -> u16 {
    available.width.saturating_sub(CARD_CHROME)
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
                lines.push(muted(
                    theme,
                    "pacman wasn't found. apt, dnf and zypper support arrives in step 9.",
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
        let counts = pacman::repo_counts(packages);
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

/// The colour of the `index`th of `count` repos in the bar: a gradient from the card
/// colour to a deep shade of it, so neighbouring repos stay distinct.
fn repo_shade(look: Look, index: usize, count: usize) -> Rgb {
    let t = if count > 1 {
        index as f32 / (count - 1) as f32
    } else {
        0.0
    };
    look.card.lerp(look.theme.bg, 0.6 * t)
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

    fn card(&self) -> Option<Card> {
        Some(Card::Repo)
    }

    fn size(&self, available: Rect, search: &str) -> Size {
        let lines = self.lines(Look::for_measuring(), search, wide_width(available));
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
// AUR and foreign packages.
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
        lines.push(muted(theme, "From the AUR or built locally"));
        if foreign.is_empty() {
            lines.push(muted(theme, "None installed"));
            return lines;
        }
        lines.push(Line::default());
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

/// Adds a list to `lines`: under a match count while searching, capped, with "+ N more".
fn list_with_search(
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

impl Panel for ForeignPanel {
    fn title(&self) -> &str {
        "AUR and foreign"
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
}

impl FlatpakPanel {
    /// A Flatpak panel reading from `loader`.
    pub fn new(loader: Loader) -> FlatpakPanel {
        FlatpakPanel { loader }
    }

    /// The panel's text at `width` columns.
    fn lines(&self, look: Look, search: &str, width: u16) -> Vec<Line<'static>> {
        let theme = look.theme;
        let Some(software) = self.loader.value() else {
            return waiting(theme, &self.loader);
        };
        let Some(flatpaks) = &software.flatpaks else {
            return vec![muted(theme, "not available: flatpak isn't installed")];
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
        lines.push(Line::default());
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

    fn card(&self) -> Option<Card> {
        Some(Card::Flatpak)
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
            lines.push(muted(theme, format!("None in {APPIMAGE_PLACES}")));
            return lines;
        }
        lines.push(Line::default());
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
        }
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
        assert!(t.contains("pacman wasn't found"), "{t}");
    }
}
