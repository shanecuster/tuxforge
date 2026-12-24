//! Panels: the self-contained cards every view is built from.
//!
//! A panel owns its own data, knows how to refresh it, and draws itself inside the card the
//! UI gives it. Views are nothing more than an ordered list of panels ([`for_view`]), so
//! adding a statistic later means writing one new [`Panel`] and adding it to a list; no other
//! panel changes.
//!
//! This file also holds the card layout ([`layout`]): cards flow left to right in as many
//! columns as the terminal is wide enough for, so they reflow on small terminals.

use ratatui::{Frame, layout::Rect};

use crate::config::Config;
use crate::history::Shared;
use crate::theme::{Card, Rgb, Theme};
use crate::view::View;
use crate::widgets::Look;

/// What every panel can read while drawing: the colours, and the screen-wide switches.
pub struct Ctx<'a> {
    /// The current theme (it may be a preview while the theme picker is open).
    pub theme: &'a Theme,
    /// Screenshot mode: panels must pass private values through [`crate::privacy::shown`].
    pub screenshot: bool,
    /// The `/` search text, empty when there is none. Panels with lists filter by it.
    pub search: &'a str,
    /// Show full history lines (Commands view, `f`). Already false in screenshot mode.
    pub full_lines: bool,
    /// This card's own colour (see [`Panel::card`]).
    pub card: Rgb,
}

impl Ctx<'_> {
    /// The theme and this card's colour together, for the drawing helpers.
    pub fn look(&self) -> Look<'_> {
        Look {
            theme: self.theme,
            card: self.card,
        }
    }
}

/// How much room a panel wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Height in terminal rows, including the card's border.
    pub height: u16,
    /// `true` = take a whole row to itself, whatever the terminal width.
    pub wide: bool,
    /// `true` = a graph card that fills the spare height under the other cards. `height`
    /// is then its minimum. Fill cards go below all the others whatever their place in the
    /// list, stretch to the bottom of the window, and are the first thing hidden when the
    /// window is too small (see [`layout`]).
    pub fill: bool,
}

impl Default for Size {
    fn default() -> Self {
        Size {
            height: 7,
            wide: false,
            fill: false,
        }
    }
}

/// One card on a view. Only `title` and `render` are required; the rest have do-nothing
/// defaults so a simple panel stays simple.
pub trait Panel {
    /// The card's title, drawn in its top border.
    fn title(&self) -> &str;

    /// Whether this card has anything to do with this system. One that doesn't (AUR updates on
    /// Debian, Flatpaks without flatpak) is left out. A card whose check failed, or that only
    /// needs a tool installing, still applies: it says so. Asked on every draw, so it must
    /// be cheap, and `refresh` is called either way.
    fn applies(&self) -> bool {
        true
    }

    /// Which card colour this panel uses for its border, title, names and gradients.
    /// `None` (the default) draws a plain card.
    fn card(&self) -> Option<Card> {
        None
    }

    /// How much room the panel wants. `available` is as wide as the card will be (border
    /// included) and as tall as the whole view; `search` is the `/` search text (panels with
    /// lists shrink to their matches). Called on every draw, so it may change with the data,
    /// the search or the window size. Whether the card is `wide` or `fill` must not depend on
    /// the width, since those decide which row, and so which width, the card gets
    /// (see [`measure`]).
    fn size(&self, _available: Rect, _search: &str) -> Size {
        Size::default()
    }

    /// Re-reads slow data. Called when the view is first opened and when `r` is pressed.
    fn refresh(&mut self) {}

    /// Updates live data (gauges, graphs). Called about once a second while the panel's
    /// view is on screen.
    fn tick(&mut self) {}

    /// Full history lines were turned on or off (`f` on the Commands view). Panels that
    /// show history load the lines when `on` and drop them when not.
    fn reveal(&mut self, _on: bool) {}

    /// Draws the panel's contents into `area`, the inside of its card (the UI has already
    /// drawn the border and title).
    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx);
}

/// The panels that make up `view`, in reading order.
///
/// `config` carries settings some panels need (the public IP switch); `history` is the
/// shared sample history the graph cards draw. Panels that share slow data (Software,
/// Updates, Insights) share one loader, so it is read once per view.
pub fn for_view(view: View, config: &Config, history: &Shared) -> Vec<Box<dyn Panel>> {
    use crate::panels::commands::{
        ActivityPanel, AliasPanel, HistoryPanel as RecentPanel, Loader as CommandsLoader, NewPanel,
        SubcommandsPanel, TopPanel,
    };
    use crate::panels::graphs::{GraphPanel, Kind};
    use crate::panels::hardware::{
        CpuPanel, DrivesPanel, GpuPanel, MemoryPanel, NetworkPanel, SensorsPanel,
    };
    use crate::panels::insights::{
        BackupsPanel, BootPanel, FailedPanel, LeftoversPanel, Loader as InsightsLoader,
        OrphansPanel, SnapshotsPanel,
    };
    use crate::panels::overview::{SystemPanel, UsagePanel};
    use crate::panels::software::{
        AppImagePanel, FlatpakPanel, ForeignPanel, InstallsPanel, KernelPanel, LargestPanel,
        Loader, RepoPanel,
    };
    use crate::panels::updates::{Checker, HistoryPanel, SourcePanel, StatusPanel};
    use crate::updates::Source;

    match view {
        View::Overview => {
            vec![
                Box::new(SystemPanel::new()),
                Box::new(UsagePanel::new()),
                // Graphs fill the height below; hidden first in small windows.
                Box::new(GraphPanel::new(Kind::Cpu, history)),
                Box::new(GraphPanel::new(Kind::Ram, history)),
                Box::new(GraphPanel::new(Kind::Network, history)),
                Box::new(GraphPanel::new(Kind::Temperature, history)),
            ]
        }
        View::Hardware => {
            vec![
                Box::new(CpuPanel::new()),
                Box::new(GpuPanel::new()),
                Box::new(MemoryPanel::new()),
                Box::new(DrivesPanel::new()),
                Box::new(NetworkPanel::new(config)),
                Box::new(SensorsPanel::new()),
                Box::new(GraphPanel::new(Kind::Cpu, history)),
                Box::new(GraphPanel::new(Kind::Gpu, history)),
                Box::new(GraphPanel::new(Kind::Network, history)),
                Box::new(GraphPanel::new(Kind::Disk, history)),
            ]
        }
        View::Software => {
            // One loader shared by the cards, so the packages are read once.
            let loader = Loader::new();
            vec![
                Box::new(KernelPanel::new(loader.clone())),
                Box::new(RepoPanel::new(loader.clone())),
                Box::new(ForeignPanel::new(loader.clone())),
                Box::new(FlatpakPanel::new(loader.clone())),
                Box::new(AppImagePanel::new(loader.clone())),
                // Fill cards: under the lists, hidden first in small windows.
                Box::new(LargestPanel::new(loader.clone())),
                Box::new(InstallsPanel::new(loader)),
            ]
        }
        View::Updates => {
            // One checker shared by the cards, so each source is checked once.
            let checker = Checker::new();
            vec![
                Box::new(StatusPanel::new(checker.clone())),
                Box::new(SourcePanel::new(Source::Repo, checker.clone())),
                Box::new(SourcePanel::new(Source::Aur, checker.clone())),
                Box::new(SourcePanel::new(Source::Flatpak, checker.clone())),
                Box::new(SourcePanel::new(Source::Firmware, checker.clone())),
                // Fill card: under the others, hidden first in small windows.
                Box::new(HistoryPanel::new(checker)),
            ]
        }
        View::Insights => {
            // One loader shared by the cards, so each source is read once.
            let loader = InsightsLoader::new(config);
            vec![
                Box::new(BackupsPanel::new(loader.clone())),
                Box::new(FailedPanel::new(loader.clone())),
                Box::new(OrphansPanel::new(loader.clone())),
                Box::new(SnapshotsPanel::new(loader.clone())),
                // Fill cards: under the others, hidden first in small windows.
                Box::new(BootPanel::new(loader.clone())),
                Box::new(LeftoversPanel::new(loader)),
            ]
        }
        View::Commands => {
            // One loader shared by the cards, so the history is read once.
            let loader = CommandsLoader::new();
            vec![
                Box::new(RecentPanel::new(loader.clone())),
                Box::new(TopPanel::new(loader.clone())),
                Box::new(SubcommandsPanel::new(loader.clone())),
                Box::new(AliasPanel::new(loader.clone())),
                Box::new(NewPanel::new(loader.clone())),
                // Fill card: under the others, hidden first in small windows.
                Box::new(ActivityPanel::new(loader)),
            ]
        }
    }
}

/// The narrowest a card may be before the grid drops a column.
pub const MIN_CARD_WIDTH: u16 = 38;

/// The most columns the grid uses, however wide the terminal.
pub const MAX_COLUMNS: u16 = 3;

/// How many columns of cards fit in `width` terminal columns (always at least one).
pub fn columns_for(width: u16) -> u16 {
    (width / MIN_CARD_WIDTH).clamp(1, MAX_COLUMNS)
}

/// Columns lost to a card's border (2) and padding (2).
pub const CARD_CHROME: u16 = 4;

/// How many columns a card's contents get when the card is as wide as `available`: its
/// width minus its border and padding.
pub fn card_width(available: Rect) -> u16 {
    available.width.saturating_sub(CARD_CHROME)
}

/// The height of a card showing `lines` lines.
pub fn card_height(lines: usize) -> u16 {
    u16::try_from(lines).unwrap_or(u16::MAX).saturating_add(2)
}

/// The result of laying out one view's cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    /// `(panel index, card area)` for every card that is at least partly on screen.
    pub cards: Vec<(usize, Rect)>,
    /// How many rows of cards there are in total.
    pub rows: usize,
    /// Whether some cards are below the bottom edge (so the footer can say "more").
    pub more_below: bool,
}

/// The narrowest a fill (graph) card may be before fill cards use more rows.
pub const MIN_FILL_WIDTH: u16 = 30;

/// The fewest rows a card cut off by the bottom edge may show: its top border, one line and
/// its bottom border. With less room than that its row waits below the edge instead.
pub const MIN_CUT_HEIGHT: u16 = 3;

/// Asks every panel for its size at the width its card will really get. Which cards share a
/// row depends only on `wide` and `fill`, so the panels are asked once at full width to learn
/// those, then again for each card that turns out narrower.
pub fn measure(panels: &[&dyn Panel], area: Rect, search: &str) -> Vec<Size> {
    let mut sizes: Vec<Size> = panels.iter().map(|p| p.size(area, search)).collect();
    let fill: Vec<usize> = (0..sizes.len()).filter(|&i| sizes[i].fill).collect();
    let mut rows = card_rows(&sizes, area.width);
    if !fill.is_empty() {
        rows.extend(fill_rows(&fill, area.width));
    }
    for row in rows.iter().filter(|row| row.len() > 1) {
        for (n, &i) in row.iter().enumerate() {
            let (_, width) = split(area.width, row.len(), n);
            sizes[i] = panels[i].size(Rect { width, ..area }, search);
        }
    }
    sizes
}

/// Groups the normal (not fill) cards into rows for a view `width` columns wide: left to
/// right until a row holds [`columns_for`] of them, with a wide card always on its own.
fn card_rows(sizes: &[Size], width: u16) -> Vec<Vec<usize>> {
    let columns = usize::from(columns_for(width));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    for (i, size) in sizes.iter().enumerate().filter(|(_, s)| !s.fill) {
        if size.wide {
            // Close the open row, then give the wide card its own.
            if !current.is_empty() {
                rows.push(std::mem::take(&mut current));
            }
            rows.push(vec![i]);
        } else {
            current.push(i);
            if current.len() == columns {
                rows.push(std::mem::take(&mut current));
            }
        }
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

/// Places cards with the given `sizes` into `area`, skipping the first `scroll` rows of cards.
///
/// Cards fill a row left to right until it holds [`columns_for`] of them; a wide card always
/// gets a row to itself. Cards in a row share its width evenly (so a lone last card spans the
/// whole row) and the row is as tall as its tallest card. A row that only partly fits at the
/// bottom is cut short rather than hidden, unless less than [`MIN_CUT_HEIGHT`] would show.
///
/// Fill cards (graphs) come last, in rows of their own, and share whatever height the other
/// cards leave, each row getting at least its cards' minimum height. Only whole fill rows
/// are shown: when even one doesn't fit (a small window, or the view is scrolled), the
/// graphs are hidden so the other cards keep all the room. Fill cards never count as rows
/// to scroll to or as "more below".
pub fn layout(sizes: &[Size], area: Rect, scroll: usize) -> Grid {
    let rows = card_rows(sizes, area.width);

    // Stack the visible rows top to bottom.
    let mut cards = Vec::new();
    let mut y = area.y;
    let bottom = area.bottom();
    let mut more_below = false;
    for row in rows.iter().skip(scroll) {
        if y >= bottom {
            more_below = true;
            break;
        }
        let wanted = row.iter().map(|&i| sizes[i].height).max().unwrap_or(0);
        let height = wanted.min(bottom - y);
        if height < wanted {
            more_below = true;
            // An empty box says nothing; "↓ more" in the footer says it better.
            if height < MIN_CUT_HEIGHT && !cards.is_empty() {
                break;
            }
        }
        place_row(&mut cards, row, area, y, height);
        y += height;
    }

    // The fill cards, in the room that's left.
    let fill: Vec<usize> = (0..sizes.len()).filter(|&i| sizes[i].fill).collect();
    if !fill.is_empty() && scroll == 0 && !more_below {
        let fill_rows = fill_rows(&fill, area.width);
        let mins: Vec<u16> = fill_rows
            .iter()
            .map(|row| row.iter().map(|&i| sizes[i].height).max().unwrap_or(0))
            .collect();
        // As many whole rows as fit at their minimum height.
        let room = bottom - y;
        let mut used = 0;
        let shown = mins
            .iter()
            .take_while(|&&m| {
                used += m;
                used <= room
            })
            .count();
        if shown > 0 {
            // Share the spare height out evenly; the last row takes the leftover rows.
            let spare = room - mins[..shown].iter().sum::<u16>();
            let each = spare / shown as u16;
            for (n, row) in fill_rows[..shown].iter().enumerate() {
                let mut height = mins[n] + each;
                if n + 1 == shown {
                    height = bottom - y;
                }
                place_row(&mut cards, row, area, y, height);
                y += height;
            }
        }
    }

    Grid {
        cards,
        rows: rows.len(),
        more_below,
    }
}

/// Splits the fill cards into rows at `width`: as few rows as the minimum width allows,
/// with the cards spread evenly (four graphs make 2 + 2, not 3 + 1).
fn fill_rows(fill: &[usize], width: u16) -> Vec<Vec<usize>> {
    let max_columns = usize::from((width / MIN_FILL_WIDTH).max(1));
    let rows = fill.len().div_ceil(max_columns);
    let per_row = fill.len().div_ceil(rows);
    fill.chunks(per_row).map(<[usize]>::to_vec).collect()
}

/// Adds the cards of one `row` at height `y`, splitting `area`'s width evenly (the last
/// card takes any leftover columns).
fn place_row(cards: &mut Vec<(usize, Rect)>, row: &[usize], area: Rect, y: u16, height: u16) {
    for (n, &i) in row.iter().enumerate() {
        let (offset, width) = split(area.width, row.len(), n);
        cards.push((i, Rect::new(area.x + offset, y, width, height)));
    }
}

/// Where the `n`th of `count` cards sharing `width` columns starts, and how wide it is.
fn split(width: u16, count: usize, n: usize) -> (u16, u16) {
    let (count, n) = (count as u16, n as u16);
    let base = width / count;
    let offset = base * n;
    if n + 1 == count {
        (offset, width - offset)
    } else {
        (offset, base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A normal card of the given height.
    fn card(height: u16) -> Size {
        Size {
            fill: false,
            height,
            wide: false,
        }
    }

    #[test]
    fn column_count_follows_the_width() {
        assert_eq!(columns_for(0), 1);
        assert_eq!(columns_for(MIN_CARD_WIDTH - 1), 1);
        assert_eq!(columns_for(MIN_CARD_WIDTH * 2), 2);
        assert_eq!(columns_for(500), MAX_COLUMNS);
    }

    #[test]
    fn every_view_has_panels() {
        for view in View::ALL {
            assert!(
                !for_view(
                    view,
                    &crate::config::Config::default(),
                    &crate::history::History::shared()
                )
                .is_empty(),
                "{view:?}"
            );
        }
    }

    #[test]
    fn cards_fill_rows_and_a_lone_last_card_spans_the_row() {
        let area = Rect::new(0, 0, 120, 100); // 3 columns
        let grid = layout(&[card(5), card(7), card(5), card(4)], area, 0);
        assert_eq!(grid.rows, 2);
        assert!(!grid.more_below);
        let rects: Vec<Rect> = grid.cards.iter().map(|&(_, r)| r).collect();
        // Row one: three cards 40 wide, all as tall as the tallest (7).
        assert_eq!(rects[0], Rect::new(0, 0, 40, 7));
        assert_eq!(rects[1], Rect::new(40, 0, 40, 7));
        assert_eq!(rects[2], Rect::new(80, 0, 40, 7));
        // Row two: the last card alone, full width.
        assert_eq!(rects[3], Rect::new(0, 7, 120, 4));
    }

    /// A fill (graph) card with the given minimum height.
    fn graph(height: u16) -> Size {
        Size {
            height,
            wide: false,
            fill: true,
        }
    }

    #[test]
    fn graphs_fill_the_spare_height_below_the_other_cards() {
        // 100 wide fits three graphs a row, so four make two rows of two (not 3 + 1).
        let area = Rect::new(0, 0, 100, 40);
        let grid = layout(&[graph(6), card(10), graph(6), graph(6), graph(6)], area, 0);
        assert_eq!(grid.rows, 1);
        // The normal card comes first even though a graph was listed before it.
        assert_eq!(grid.cards[0], (1, Rect::new(0, 0, 100, 10)));
        // 30 rows left, shared by two graph rows of 15.
        assert_eq!(grid.cards[1], (0, Rect::new(0, 10, 50, 15)));
        assert_eq!(grid.cards[2], (2, Rect::new(50, 10, 50, 15)));
        assert_eq!(grid.cards[4].1, Rect::new(50, 25, 50, 15));
        // 120 wide: all four in one row.
        let grid = layout(
            &[card(10), graph(6), graph(6), graph(6), graph(6)],
            Rect::new(0, 0, 120, 40),
            0,
        );
        assert!(
            grid.cards[1..]
                .iter()
                .all(|&(_, r)| r.y == 10 && r.height == 30)
        );
    }

    #[test]
    fn small_windows_hide_graphs_before_other_cards() {
        let sizes = [card(10), graph(6), graph(6), graph(6), graph(6)];
        // 60 wide: two graph rows of two. Room for one row: only the first two show.
        let grid = layout(&sizes, Rect::new(0, 0, 60, 18), 0);
        let shown: Vec<usize> = grid.cards.iter().map(|&(i, _)| i).collect();
        assert_eq!(shown, vec![0, 1, 2]);
        // No room for any graph: the normal card keeps the space, nothing is "more".
        let grid = layout(&sizes, Rect::new(0, 0, 60, 12), 0);
        assert_eq!(grid.cards.len(), 1);
        assert!(!grid.more_below);
        // Overflowing normal cards: no graphs.
        let grid = layout(&[card(10), card(10), graph(3)], Rect::new(0, 0, 30, 15), 0);
        assert!(grid.cards.iter().all(|&(i, _)| i != 2));
        assert!(grid.more_below);
    }

    #[test]
    fn a_wide_card_gets_its_own_row() {
        let area = Rect::new(0, 0, 120, 100);
        let wide = Size {
            height: 3,
            wide: true,
            fill: false,
        };
        let grid = layout(&[card(5), wide, card(5)], area, 0);
        assert_eq!(grid.rows, 3);
        assert_eq!(grid.cards[1], (1, Rect::new(0, 5, 120, 3)));
    }

    #[test]
    fn narrow_terminals_stack_cards_in_one_column() {
        let grid = layout(&[card(5), card(5)], Rect::new(0, 0, 30, 100), 0);
        assert_eq!(grid.rows, 2);
        assert_eq!(grid.cards[1].1, Rect::new(0, 5, 30, 5));
    }

    /// A panel that records nothing but the width it was measured at, as its height.
    struct Probe {
        wide: bool,
        fill: bool,
    }

    impl Panel for Probe {
        fn title(&self) -> &str {
            "probe"
        }

        fn size(&self, available: Rect, _search: &str) -> Size {
            Size {
                height: available.width,
                wide: self.wide,
                fill: self.fill,
            }
        }

        fn render(&self, _: &mut Frame, _: Rect, _: &Ctx) {}
    }

    #[test]
    fn cards_are_measured_at_the_width_they_are_drawn() {
        let probe = |wide, fill| Box::new(Probe { wide, fill }) as Box<dyn Panel>;
        // Every mix of rows: two then a wide one, a full row of three, a lone card, graphs.
        let panels = vec![
            probe(false, false),
            probe(false, false),
            probe(true, false),
            probe(false, false),
            probe(false, false),
            probe(false, false),
            probe(false, false),
            probe(false, true),
            probe(false, true),
        ];
        for width in [80, 120, 150] {
            let area = Rect::new(0, 0, width, 5000);
            let panels: Vec<&dyn Panel> = panels.iter().map(|p| p.as_ref()).collect();
            let sizes = measure(&panels, area, "");
            let grid = layout(&sizes, area, 0);
            assert_eq!(grid.cards.len(), panels.len());
            for (i, card) in grid.cards {
                assert_eq!(sizes[i].height, card.width, "card {i} at {width}");
            }
        }
    }

    #[test]
    fn a_row_with_no_room_for_a_line_waits_below() {
        // Two rows left under the first card: too few for a border and a line.
        let grid = layout(&[card(5), card(5)], Rect::new(0, 0, 30, 7), 0);
        assert_eq!(grid.cards.len(), 1);
        assert!(grid.more_below);
        // The first card always shows, however short the window.
        let grid = layout(&[card(5)], Rect::new(0, 0, 30, 2), 0);
        assert_eq!(grid.cards.len(), 1);
    }

    #[test]
    fn overflow_is_cut_and_reported_and_scroll_skips_rows() {
        let area = Rect::new(0, 0, 30, 8);
        let grid = layout(&[card(5), card(5), card(5)], area, 0);
        assert!(grid.more_below);
        // The second card is cut to the 3 rows left.
        assert_eq!(grid.cards[1].1.height, 3);
        // Scrolling by two rows shows only the last card.
        let grid = layout(&[card(5), card(5), card(5)], area, 2);
        assert_eq!(grid.cards, vec![(2, Rect::new(0, 0, 30, 5))]);
        assert!(!grid.more_below);
    }
}
