//! Drawing: turns an [`App`] into what's on screen.
//!
//! The screen has three bands:
//! ```text
//!  tuxforge  Overview  Hardware  Software  Updates  Insights        hostname
//! ┌ System ──────────────┐┌ Usage ───────────────┐
//! │ cards from the view  ││                      │
//! └──────────────────────┘└──────────────────────┘
//!  o h s u i views · t theme · r refresh · / search · x screenshot · q quit
//! ```
//! plus the theme picker drawn on top when it is open. Every colour comes from the theme.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Padding, Paragraph},
};

use crate::app::{App, Mode};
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

    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, header, app);
    let more_below = draw_body(frame, body, app);
    draw_footer(frame, footer, app, more_below);

    if let Mode::ThemePicker { selected, .. } = app.mode {
        draw_picker(frame, selected, app);
    }
}

/// The top line: app name, view tabs, and the hostname (or the screenshot badge) on the right.
fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme;
    let mut spans = vec![Span::styled(
        " tuxforge ",
        Style::new()
            .fg(color(theme.accent))
            .add_modifier(Modifier::BOLD),
    )];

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
    frame.render_widget(Line::from(spans), area);

    // Right side: the screenshot badge replaces the hostname, so it is never on screen then.
    let right = if app.screenshot {
        Span::styled(
            " SCREENSHOT MODE ",
            Style::new()
                .fg(color(theme.bg))
                .bg(color(theme.warn))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        let host = app.hostname.as_deref().unwrap_or("unknown host");
        let host = privacy::shown(host, Private::Hostname, app.screenshot);
        Span::styled(format!("{host} "), Style::new().fg(color(theme.muted)))
    };
    frame.render_widget(Line::from(right).right_aligned(), area);
}

/// The middle band: the current view's cards. Returns whether some are below the bottom edge.
fn draw_body(frame: &mut Frame, area: Rect, app: &mut App) -> bool {
    // Lay out once to learn the row count, keep the scroll inside it, then lay out for real.
    let sizes: Vec<panel::Size> = app.panels().iter().map(|p| p.size()).collect();
    let rows = panel::layout(&sizes, area, 0).rows;
    app.clamp_scroll(rows);
    let grid = panel::layout(&sizes, area, app.scroll());

    let theme = app.theme;
    let ctx = Ctx {
        theme,
        screenshot: app.screenshot,
        search: &app.search,
    };
    for &(index, card) in &grid.cards {
        let panel = &app.panels()[index];
        // One column of padding keeps panel text off the border.
        let block = Block::bordered()
            .padding(Padding::horizontal(1))
            .border_style(Style::new().fg(color(theme.border)))
            .title(Span::styled(
                format!(" {} ", panel.title()),
                Style::new()
                    .fg(color(theme.accent))
                    .add_modifier(Modifier::BOLD),
            ));
        let inner = block.inner(card);
        frame.render_widget(block, card);
        panel.render(frame, inner, &ctx);
    }
    grid.more_below
}

/// The bottom line: the search being typed, the last message, or the key hints.
fn draw_footer(frame: &mut Frame, area: Rect, app: &App, more_below: bool) {
    let theme = app.theme;
    let key = Style::new().fg(color(theme.accent));
    let muted = Style::new().fg(color(theme.muted));

    let line = if app.mode == Mode::Search {
        // A bar after the text stands in for a cursor.
        Line::from(vec![
            Span::styled(" /", key),
            Span::styled(format!("{}▏", app.search), Style::new().fg(color(theme.fg))),
            Span::styled("  Enter keep · Esc clear", muted),
        ])
    } else if let Some(status) = &app.status {
        Line::styled(format!(" {status}"), Style::new().fg(color(theme.fg)))
    } else {
        // Key hints: the key in the accent colour, what it does in muted text.
        let hints: &[(&str, &str)] = &[
            ("o h s u i", "views"),
            ("t", "theme"),
            ("r", "refresh"),
            ("/", "search"),
            ("x", "screenshot"),
            ("q", "quit"),
        ];
        let mut spans = vec![Span::raw(" ")];
        for (n, (k, what)) in hints.iter().enumerate() {
            if n > 0 {
                spans.push(Span::styled(" · ", muted));
            }
            spans.push(Span::styled(*k, key));
            spans.push(Span::styled(format!(" {what}"), muted));
        }
        if !app.search.is_empty() {
            spans.push(Span::styled(format!("   search: {}", app.search), key));
        }
        Line::from(spans)
    };
    frame.render_widget(line, area);

    // "More below" sits on the right, whatever the left side shows.
    if more_below {
        frame.render_widget(
            Line::styled("↓ more (j/k) ", Style::new().fg(color(theme.warn))).right_aligned(),
            area,
        );
    }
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
        let screen = render(&mut app(), 120, 30);
        assert!(screen.contains("tuxforge"));
        for view in View::ALL {
            assert!(screen.contains(view.title()), "{view:?}");
        }
        assert!(screen.contains("test-host-name"));
        // The Overview's cards are drawn.
        assert!(screen.contains("System"));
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
