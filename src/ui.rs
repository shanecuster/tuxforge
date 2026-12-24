//! Drawing: turns an [`App`] into what's on screen.
//!
//! On a tall, wide window the screen has four bands:
//! ```text
//!               ▀█▀ █ █ ▀▄▀ █▀▀ █▀█ █▀█ █▀▀ █▀▀
//!                █  █ █ ▄▀▄ █▀  █ █ █▀▄ █ █ █▀▀     the big title (banner.rs)
//!                ▀  ▀▀▀ ▀ ▀ ▀   ▀▀▀ ▀ ▀ ▀▀▀ ▀▀▀
//!                  CachyOS · Wednesday, December 23
//!   Overview  Hardware  Software  Updates  Insights                hostname
//! ┌ System ──────────────┐┌ Usage ───────────────┐
//! │ cards from the view  ││                      │
//! └──────────────────────┘└──────────────────────┘
//!  o overview · h hardware · s software · u updates · i insights · t theme · ...
//! ```
//! The footer (footer.rs) wraps onto a second line when its hints don't fit.
//! plus the theme picker drawn on top when it is open. On a short or narrow window the
//! title shrinks to one line: "tuxforge" in bold at the start of the tab line. Every colour comes from the theme.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Padding, Paragraph},
};

use crate::app::{App, Mode};
use crate::banner;
use crate::footer;
use crate::panel::{self, Ctx};
use crate::privacy::{self, Private};
use crate::theme::{THEMES, color};
use crate::view::View;

/// Draws the whole screen.
pub fn draw(frame: &mut Frame, app: &mut App) {
    let theme = app.theme;

    // Paint the theme's background everywhere first, so no terminal colour shows through.
    frame.render_widget(
        Block::new().style(Style::new().bg(color(theme.bg)).fg(color(theme.fg))),
        frame.area(),
    );

    // The big title when there's room, otherwise no title band (the tab line carries the
    // name instead).
    let area = frame.area();
    let big_title = banner::fits(area.width, area.height);
    let title_height = if big_title { banner::HEIGHT } else { 0 };
    // Title, tab line, cards, and a footer as tall as its wrapped key hints need.
    let bands = |footer_height: u16| {
        Layout::vertical([
            Constraint::Length(title_height),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(footer_height),
        ])
        .areas::<4>(area)
    };

    // The footer only shows "↓ more" when cards overflow, and that extra item may need
    // another footer line. So: size the footer without it, check for overflow, and grow the
    // footer if needed. Growing only shrinks the card area, so the overflow stays true.
    let mut footer_height = footer::height(app, area.width, false);
    let more_below = grid(app, bands(footer_height)[2]).more_below;
    if more_below {
        footer_height = footer::height(app, area.width, true);
    }
    let [title, header, body, footer_area] = bands(footer_height);

    if big_title {
        banner::draw(frame, title, theme, &tagline(app));
    }
    draw_header(frame, header, app, !big_title);
    let more_below = draw_body(frame, body, app);
    footer::draw(frame, footer_area, app, more_below);

    if let Mode::ThemePicker { selected, .. } = app.mode {
        draw_picker(frame, selected, app);
    }
}

/// The words under the big title: the distro's name and today's date, e.g.
/// "CachyOS · Wednesday, December 23".
fn tagline(app: &App) -> String {
    let today = chrono::Local::now().format("%A, %B %-d");
    format!("{} · {today}", app.os.pretty_name)
}

/// The screenshot badge, longest first: the first that fits beside the tabs is used.
const BADGES: [&str; 3] = [" SCREENSHOT MODE ", " SCREENSHOT ", " SHOT "];

/// The tab line: the view tabs, and the hostname (or the screenshot badge) on the right.
/// `with_name` puts "tuxforge" at the start, for when the big title isn't shown.
///
/// Nothing may cover a tab: a hostname that doesn't fit is left out, and the badge, which
/// must show, gets shorter and then takes the place of the "tuxforge" name.
fn draw_header(frame: &mut Frame, area: Rect, app: &App, with_name: bool) {
    let theme = app.theme;
    let mut spans = Vec::new();
    // One tab per view. The key letter is underlined; the current tab is filled in.
    for view in View::ALL {
        let base = if view == app.view {
            Style::new()
                .fg(color(theme.bg))
                .bg(color(theme.accent))
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(color(theme.muted))
        };
        let title = view.title();
        // Titles are ASCII, so splitting after the first byte is safe.
        let (first, rest) = title.split_at(1);
        spans.push(Span::raw(" "));
        spans.push(Span::styled(" ", base));
        spans.push(Span::styled(first, base.add_modifier(Modifier::UNDERLINED)));
        spans.push(Span::styled(format!("{rest} "), base));
    }
    // What the line starts with: the name, or a space to line the first tab up with the
    // cards' left border.
    const NAME: &str = " tuxforge ";
    let tabs: usize = spans.iter().map(Span::width).sum();
    let width = usize::from(area.width);
    let room = |start: usize| width.saturating_sub(start + tabs);
    let start = if with_name { NAME.len() } else { 1 };

    // Right side: the screenshot badge replaces the hostname, so it is never on screen then.
    let mut with_name = with_name;
    let right = if app.screenshot {
        let fitting = |room: usize| BADGES.into_iter().find(|b| b.len() <= room);
        let badge = fitting(room(start)).unwrap_or_else(|| {
            with_name = false;
            fitting(room(1)).unwrap_or(BADGES[2])
        });
        Some(Span::styled(
            badge,
            Style::new()
                .fg(color(theme.bg))
                .bg(color(theme.warn))
                .add_modifier(Modifier::BOLD),
        ))
    } else {
        let host = app.hostname.as_deref().unwrap_or("unknown host");
        let host = privacy::shown(host, Private::Hostname, app.screenshot);
        let host = Span::styled(format!("{host} "), Style::new().fg(color(theme.muted)));
        // One more column keeps it off the last tab.
        (host.width() < room(start)).then_some(host)
    };
    spans.insert(
        0,
        if with_name {
            Span::styled(
                NAME,
                Style::new()
                    .fg(color(theme.accent))
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(" ")
        },
    );
    frame.render_widget(Line::from(spans), area);
    if let Some(right) = right {
        frame.render_widget(Line::from(right).right_aligned(), area);
    }
}

/// Lays out the current view's cards in `area`, keeping the scroll position inside the
/// number of card rows there are.
fn grid(app: &mut App, area: Rect) -> panel::Grid {
    // Lay out once to learn the row count, keep the scroll inside it, then lay out for real.
    let sizes = panel::measure(&app.panels(), area, &app.search);
    let rows = panel::layout(&sizes, area, 0).rows;
    app.clamp_scroll(rows);
    panel::layout(&sizes, area, app.scroll())
}

/// The middle band: the current view's cards. Returns whether some are below the bottom edge.
fn draw_body(frame: &mut Frame, area: Rect, app: &mut App) -> bool {
    let grid = grid(app, area);

    let theme = app.theme;
    let panels = app.panels();
    for &(index, area) in &grid.cards {
        let panel = panels[index];
        // A panel with a card colour gets a border in that colour and its title as a filled
        // tag, so each card is recognisable at a glance. A panel without a colour stays plain.
        let (border, title, card) = match panel.card() {
            Some(card) => {
                let rgb = theme.card(card);
                let title = Style::new()
                    .fg(color(theme.bg))
                    .bg(color(rgb))
                    .add_modifier(Modifier::BOLD);
                (rgb, title, rgb)
            }
            None => (
                theme.border,
                Style::new()
                    .fg(color(theme.accent))
                    .add_modifier(Modifier::BOLD),
                theme.accent,
            ),
        };
        // One column of padding keeps panel text off the border.
        let block = Block::bordered()
            .padding(Padding::horizontal(1))
            .border_style(Style::new().fg(color(border)))
            .title(Span::styled(format!(" {} ", panel.title()), title));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let ctx = Ctx {
            theme,
            screenshot: app.screenshot,
            search: &app.search,
            full_lines: app.show_full_lines(),
            card,
        };
        panel.render(frame, inner, &ctx);
    }
    grid.more_below
}

/// The theme picker: a centred box listing every theme, the highlighted one previewed.
fn draw_picker(frame: &mut Frame, selected: usize, app: &App) {
    let theme = app.theme;
    // Two border rows, the themes, a blank line and the hint line.
    let height = THEMES.len() as u16 + 4;
    let area = centered(frame.area(), 42, height);
    frame.render_widget(Clear, area);

    let block = Block::bordered()
        .border_style(Style::new().fg(color(theme.accent)))
        .style(Style::new().bg(color(theme.bg)))
        .title(Span::styled(
            " Theme ",
            Style::new()
                .fg(color(theme.accent))
                .add_modifier(Modifier::BOLD),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line> = THEMES
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i == selected {
                Line::styled(
                    format!(" ▸ {:<37}", t.name),
                    Style::new()
                        .fg(color(theme.accent))
                        .bg(color(theme.selection))
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Line::styled(format!("   {}", t.name), Style::new().fg(color(theme.fg)))
            }
        })
        .collect();
    lines.push(Line::default());
    lines.push(Line::styled(
        " ↑↓ preview · Enter save · Esc cancel",
        Style::new().fg(color(theme.muted)),
    ));
    frame.render_widget(Paragraph::new(lines), inner);
}

/// A `width` x `height` rectangle in the middle of `outer`, shrunk to fit if needed.
fn centered(outer: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(outer.width);
    let height = height.min(outer.height);
    Rect::new(
        outer.x + (outer.width - width) / 2,
        outer.y + (outer.height - height) / 2,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

    /// All the text in a rendered buffer, row by row.
    fn text(buffer: &Buffer) -> String {
        let width = buffer.area.width as usize;
        buffer
            .content()
            .chunks(width)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n")
            .collect()
    }

    /// Renders `app` on a `width` x `height` test terminal and returns the screen text.
    fn render(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        text(terminal.backend().buffer())
    }

    /// An app that never touches the real config file.
    fn app() -> App {
        let mut app = App::new(
            Config::default(),
            std::env::temp_dir().join("tuxforge-ui-test/unused.conf"),
        );
        app.hostname = Some("test-host-name".into());
        app
    }

    #[test]
    fn header_shows_name_tabs_and_hostname() {
        let screen = render(&mut app(), 120, 20);
        assert!(screen.contains("tuxforge"));
        for view in View::ALL {
            assert!(screen.contains(view.title()), "{view:?}");
        }
        assert!(screen.contains("test-host-name"));
        // The Overview's cards are drawn.
        assert!(screen.contains("System"));
        assert!(screen.contains("Usage"));
        assert!(screen.contains("Kernel"));
    }

    #[test]
    fn tall_wide_windows_get_the_big_title() {
        let screen = render(&mut app(), 100, 40);
        assert!(screen.contains("▀█▀ █ █ ▀▄▀"));
        // The name isn't repeated on the tab line.
        assert!(!screen.contains(" tuxforge "));
    }

    #[test]
    fn short_or_narrow_windows_get_the_one_line_title() {
        for (w, h) in [(100, banner::MIN_ROWS - 1), (banner::MIN_COLUMNS - 1, 40)] {
            let screen = render(&mut app(), w, h);
            assert!(!screen.contains("▀█▀"), "{w}x{h}");
            assert!(screen.contains(" tuxforge "), "{w}x{h}");
        }
    }

    #[test]
    fn screenshot_mode_hides_the_hostname() {
        let mut app = app();
        app.screenshot = true;
        let screen = render(&mut app, 120, 30);
        assert!(!screen.contains("test-host-name"));
        assert!(screen.contains("SCREENSHOT MODE"));
    }

    #[test]
    fn nothing_covers_a_tab() {
        // 80 columns with the one-line title is the tightest supported window.
        for (w, h) in [(80, 24), (80, 50), (120, 24), (150, 45)] {
            for screenshot in [false, true] {
                let mut app = app();
                app.screenshot = screenshot;
                let screen = render(&mut app, w, h);
                for view in View::ALL {
                    assert!(screen.contains(view.title()), "{view:?} at {w}x{h}");
                }
                assert_eq!(
                    screen.contains(" SCREENSHOT") || screen.contains(" SHOT "),
                    screenshot
                );
            }
        }
    }

    #[test]
    fn picker_lists_every_theme() {
        let mut app = app();
        app.mode = Mode::ThemePicker {
            selected: 0,
            original: 0,
        };
        let screen = render(&mut app, 100, 30);
        for t in THEMES {
            assert!(screen.contains(t.name), "{}", t.name);
        }
    }

    #[test]
    fn narrow_footer_wraps_and_keeps_every_label() {
        let screen = render(&mut app(), 70, 20);
        let rows: Vec<&str> = screen.lines().collect();
        let footer = rows[rows.len() - 3..].join("\n");
        assert!(footer.contains("c commands"), "{footer}");
        assert!(footer.contains("q quit"), "{footer}");
        // 20 rows can't hold both Overview cards, so "more" shows, on its own terms.
        assert!(footer.contains("↓ more (j/k)"), "{footer}");
    }

    /// Renders `view` in `theme` and returns the buffer.
    fn render_buffer(view: View, theme: &'static crate::theme::Theme) -> Buffer {
        let mut app = app();
        app.theme = theme;
        app.handle_key(ratatui::crossterm::event::KeyEvent::new(
            ratatui::crossterm::event::KeyCode::Char(view.key()),
            ratatui::crossterm::event::KeyModifiers::NONE,
        ));
        // Two ticks so live numbers (CPU use) are filled in.
        app.tick();
        app.tick();
        let mut terminal = Terminal::new(TestBackend::new(160, 80)).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// The background colour of the first cell of `title` (a card's title tag) in `buffer`.
    fn title_background(buffer: &Buffer, title: &str) -> Option<ratatui::style::Color> {
        let width = buffer.area.width as usize;
        let tag = format!(" {title} ");
        for (y, row) in buffer.content().chunks(width).enumerate() {
            let text: Vec<&str> = row.iter().map(|c| c.symbol()).collect();
            let line = text.concat();
            if let Some(byte) = line.find(&tag) {
                // Convert the byte offset to a cell index (symbols may be multi-byte).
                let x = line[..byte].chars().count();
                return Some(buffer[(x as u16, y as u16)].bg);
            }
        }
        None
    }

    #[test]
    fn every_theme_gives_each_card_its_own_colour() {
        use crate::theme::Card;
        let hardware = [
            ("CPU", Card::Cpu),
            ("GPUs", Card::Gpus),
            ("Memory", Card::Memory),
            ("Drives", Card::Drives),
            ("Network", Card::Network),
            ("Temperatures", Card::Temperatures),
        ];
        for theme in THEMES {
            let buffer = render_buffer(View::Hardware, theme);
            for (title, card) in hardware {
                assert_eq!(
                    title_background(&buffer, title),
                    Some(color(theme.card(card))),
                    "{}: {title}",
                    theme.name
                );
            }
            // Card colours are what the screen is made of, not the status colours: count
            // cells by foreground colour.
            let count = |rgbs: &[crate::theme::Rgb]| {
                buffer
                    .content()
                    .iter()
                    .filter(|c| rgbs.iter().any(|rgb| c.fg == color(*rgb)))
                    .count()
            };
            let cards = count(&theme.cards);
            let status = count(&[theme.ok, theme.warn, theme.danger]);
            assert!(
                cards > 2 * status,
                "{}: {cards} card cells vs {status} status cells",
                theme.name
            );

            // The Overview's six cards (two, plus four graphs at this size) all differ.
            let overview = render_buffer(View::Overview, theme);
            let titles = [
                ("System", Card::Gpus),
                ("Usage", Card::Drives),
                ("CPU history", Card::Cpu),
                ("RAM history", Card::Memory),
                ("Network history", Card::Network),
                ("CPU temperature", Card::Temperatures),
            ];
            for (title, card) in titles {
                assert_eq!(
                    title_background(&overview, title),
                    Some(color(theme.card(card))),
                    "{}: {title}",
                    theme.name
                );
            }
        }
    }

    #[test]
    fn software_cards_have_their_own_colours_in_every_theme() {
        use crate::theme::Card;
        let software = [
            ("Repo packages", Card::Repo),
            ("AUR and foreign", Card::Foreign),
            ("Flatpaks", Card::Flatpak),
            ("Kernel", Card::Kernel),
            ("AppImages", Card::AppImage),
            ("Largest packages", Card::Largest),
            ("Install history", Card::Installs),
        ];
        for theme in THEMES {
            let buffer = render_buffer(View::Software, theme);
            let mut seen = Vec::new();
            for (title, card) in software {
                let bg = title_background(&buffer, title);
                assert_eq!(bg, Some(color(theme.card(card))), "{}: {title}", theme.name);
                // No two cards on the view share a colour.
                assert!(!seen.contains(&bg), "{}: {title}", theme.name);
                seen.push(bg);
            }
            // Nothing on this view is about health or load except the Kernel card's reboot
            // warning, so without one no card uses a status colour.
            // Only the cards are checked: the tabs and footer use the accent, which is
            // green in some themes.
            let width = usize::from(buffer.area.width);
            let rows = usize::from(buffer.area.height);
            let status = buffer.content()
                [(banner::HEIGHT as usize + 1) * width..(rows - 2) * width]
                .iter()
                .filter(|c| {
                    [theme.ok, theme.warn, theme.danger]
                        .iter()
                        .any(|rgb| c.fg == color(*rgb) || c.bg == color(*rgb))
                })
                .count();
            if crate::updates::reboot_needed().is_none() {
                assert_eq!(status, 0, "{}", theme.name);
            }
        }
    }

    #[test]
    fn no_two_cards_on_a_view_share_a_colour() {
        use crate::theme::Card;
        let config = Config::default();
        let history = crate::history::History::shared();
        for theme in THEMES {
            for view in View::ALL {
                let mut seen: Vec<(crate::theme::Rgb, Card)> = Vec::new();
                for panel in panel::for_view(view, &config, &history) {
                    let card = panel.card().expect("every card has a colour");
                    let rgb = theme.card(card);
                    // A Hardware graph has its card's colour on purpose; nothing else may.
                    let twin = seen.iter().any(|(c, other)| *c == rgb && *other != card);
                    assert!(!twin, "{}: {view:?} {}", theme.name, panel.title());
                    seen.push((rgb, card));
                }
            }
        }
    }

    #[test]
    fn insights_cards_have_their_own_colours_in_every_theme() {
        use crate::theme::Card;
        // Only the main cards: the fill graphs below them depend on the history
        // this machine has, so they may not all show.
        let insights = [
            ("Backups", Card::Backups),
            ("Failed services", Card::FailedUnits),
            ("Orphans", Card::Orphans),
            ("Snapshots", Card::Snapshots),
        ];
        for theme in THEMES {
            let buffer = render_buffer(View::Insights, theme);
            let mut seen = Vec::new();
            for (title, card) in insights {
                let bg = title_background(&buffer, title);
                assert_eq!(bg, Some(color(theme.card(card))), "{}: {title}", theme.name);
                assert!(!seen.contains(&bg), "{}: {title}", theme.name);
                seen.push(bg);
            }
        }
    }

    #[test]
    fn commands_cards_have_their_own_colours_in_every_theme() {
        use crate::theme::Card;
        let cards = [
            ("Recent history", Card::History),
            ("Top commands", Card::Commands),
            ("Top subcommands", Card::Subcommands),
            ("Alias suggestions", Card::Aliases),
            ("New this week", Card::NewCommands),
        ];
        for theme in THEMES {
            let buffer = render_buffer(View::Commands, theme);
            let mut seen = Vec::new();
            for (title, card) in cards {
                let bg = title_background(&buffer, title);
                assert_eq!(bg, Some(color(theme.card(card))), "{}: {title}", theme.name);
                assert!(!seen.contains(&bg), "{}: {title}", theme.name);
                seen.push(bg);
            }
        }
    }

    #[test]
    fn tiny_terminals_do_not_panic() {
        let mut app = app();
        app.mode = Mode::ThemePicker {
            selected: 3,
            original: 0,
        };
        for (w, h) in [(1, 1), (10, 3), (20, 5), (40, 8)] {
            render(&mut app, w, h);
        }
    }
}
