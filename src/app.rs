//! The app's state and what each key does to it.
//!
//! Everything the screen shows is decided from an [`App`]: the current view, theme, mode
//! and switches. Keys change the `App`; the UI ([`crate::ui`]) only reads it. Keeping the two
//! apart means key handling can be tested without a terminal.

use std::path::PathBuf;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{self, Config};
use crate::history::{History, Shared};
use crate::os::OsRelease;
use crate::panel::{self, Panel};
use crate::privacy;
use crate::theme::{self, THEMES, Theme};
use crate::view::View;

/// What the keyboard is currently talking to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The dashboard itself.
    Normal,
    /// The theme picker popup. `selected` is the highlighted row (already previewed);
    /// `original` is the theme to put back if the picker is cancelled. Both index `THEMES`.
    ThemePicker {
        /// The highlighted theme.
        selected: usize,
        /// The theme in use when the picker opened.
        original: usize,
    },
    /// Typing a search after `/`.
    Search,
}

/// The whole app's state.
pub struct App {
    /// The view on screen.
    pub view: View,
    /// The active theme (a preview while the picker is open).
    pub theme: &'static Theme,
    /// What the keyboard is driving.
    pub mode: Mode,
    /// Screenshot mode (`x`): hides IP and MAC addresses, serials, the hostname and full
    /// history lines.
    pub screenshot: bool,
    /// Full history lines shown on the Commands view (`f`). Never on in screenshot mode,
    /// and turned off when you leave the view; see [`App::show_full_lines`].
    reveal: bool,
    /// The search text typed after `/`; empty when there is no search.
    pub search: String,
    /// A one-line message for the footer ("Theme: Nord"), cleared by the next key.
    pub status: Option<String>,
    /// The machine's hostname, if it could be read. Shown in the header.
    pub hostname: Option<String>,
    /// The distro's identity from `/etc/os-release` (its name is in the title's tagline).
    pub os: OsRelease,
    /// The settings read at start-up.
    pub config: Config,
    /// Where `tuxforge.conf` lives; the theme picker saves there.
    config_path: PathBuf,
    /// Recent CPU, RAM, GPU, network, disk and temperature samples for the graph cards.
    history: Shared,
    /// Each view's panels, indexed like [`View::ALL`].
    panels: Vec<Vec<Box<dyn Panel>>>,
    /// Whether each view's panels have been refreshed yet (they load on first visit).
    loaded: [bool; View::ALL.len()],
    /// How many rows of cards each view is scrolled down by.
    scroll: [usize; View::ALL.len()],
    /// Set by `q` / `Ctrl+C`; the main loop exits when it sees it.
    pub should_quit: bool,
}

impl App {
    /// Builds the app from the loaded settings. `config_path` is where theme changes are saved.
    pub fn new(config: Config, config_path: PathBuf) -> App {
        // The graphs' history; the first sample sets the counters rates are measured from.
        let history = History::shared();
        history.borrow_mut().sample();
        // Each view's panels, built before `config` moves into the struct.
        let panels = View::ALL
            .iter()
            .map(|&v| panel::for_view(v, &config, &history))
            .collect();
        let mut app = App {
            view: View::Overview,
            theme: theme::find_or_default(&config.theme),
            mode: Mode::Normal,
            screenshot: false,
            reveal: false,
            search: String::new(),
            status: None,
            hostname: privacy::hostname(),
            os: OsRelease::load(),
            config,
            config_path,
            panels,
            history,
            loaded: [false; View::ALL.len()],
            scroll: [0; View::ALL.len()],
            should_quit: false,
        };
        app.load_view();
        app
    }

    /// Whether full history lines are shown: asked for with `f`, and never in screenshot
    /// mode (checked here too, so no path can show them while it's on).
    pub fn show_full_lines(&self) -> bool {
        self.reveal && !self.screenshot && self.view == View::Commands
    }

    /// Turns full history lines on or off, telling every panel so the Commands view can
    /// read the lines when they're wanted and drop them when they're not.
    fn set_reveal(&mut self, on: bool) {
        if self.reveal == on {
            return;
        }
        self.reveal = on;
        for panel in self.panels.iter_mut().flatten() {
            panel.reveal(on);
        }
    }

    /// The current view's panels that apply to this system, for drawing.
    pub fn panels(&self) -> Vec<&dyn Panel> {
        self.panels[self.view.index()]
            .iter()
            .map(|p| p.as_ref())
            .filter(|p| p.applies())
            .collect()
    }

    /// How many rows of cards the current view is scrolled down by.
    pub fn scroll(&self) -> usize {
        self.scroll[self.view.index()]
    }

    /// Keeps the current view's scroll within its `rows` of cards. The UI calls this after
    /// layout, since only it knows how many rows the terminal width produces.
    pub fn clamp_scroll(&mut self, rows: usize) {
        let at = self.view.index();
        self.scroll[at] = self.scroll[at].min(rows.saturating_sub(1));
    }

    /// Called about once a second: samples the graphs' history (whatever view is shown, so
    /// graphs are ready when you switch) and lets the visible panels update live data.
    pub fn tick(&mut self) {
        self.history.borrow_mut().sample();
        for panel in &mut self.panels[self.view.index()] {
            panel.tick();
        }
    }

    /// Handles one key press.
    pub fn handle_key(&mut self, key: KeyEvent) {
        // Ctrl+C always quits, whatever is open, as in most terminal programs.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        // Any key clears the last message, so it never goes stale.
        self.status = None;
        match self.mode {
            Mode::Normal => self.normal_key(key),
            Mode::ThemePicker { selected, original } => self.picker_key(key, selected, original),
            Mode::Search => self.search_key(key),
        }
    }

    /// Keys on the dashboard itself.
    fn normal_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Tab => self.switch_to(self.view.next()),
            KeyCode::BackTab => self.switch_to(self.view.prev()),
            KeyCode::Char('t') => {
                // Open the picker on the current theme; it previews as you move.
                let index = theme::index_of(self.theme.name);
                self.mode = Mode::ThemePicker {
                    selected: index,
                    original: index,
                };
            }
            KeyCode::Char('r') => {
                self.refresh_view();
                self.status = Some(format!("Refreshed {}", self.view.title()));
            }
            KeyCode::Char('/') => self.mode = Mode::Search,
            KeyCode::Char('f') if self.view == View::Commands => {
                if self.screenshot {
                    self.status = Some("Full lines stay hidden in screenshot mode".into());
                } else {
                    self.set_reveal(!self.reveal);
                    self.status = Some(
                        if self.reveal {
                            "Showing full lines (kept in memory only; f hides them)"
                        } else {
                            "Showing command names only"
                        }
                        .into(),
                    );
                }
            }
            KeyCode::Char('x') => {
                self.screenshot = !self.screenshot;
                // Screenshot mode drops full lines at once.
                if self.screenshot {
                    self.set_reveal(false);
                }
                self.status = Some(
                    if self.screenshot {
                        "Screenshot mode on: private details hidden"
                    } else {
                        "Screenshot mode off"
                    }
                    .to_string(),
                );
            }
            KeyCode::Down | KeyCode::Char('j') => self.scroll[self.view.index()] += 1,
            KeyCode::Up | KeyCode::Char('k') => {
                let at = self.view.index();
                self.scroll[at] = self.scroll[at].saturating_sub(1);
            }
            // Esc clears a finished search.
            KeyCode::Esc => self.search.clear(),
            // View letters (o h s u i) and numbers (1-5).
            KeyCode::Char(c) => {
                if let Some(view) = View::from_key(c) {
                    self.switch_to(view);
                }
            }
            _ => {}
        }
    }

    /// Keys inside the theme picker. Moving the selection previews the theme at once, as in
    /// zerohour; `Enter` keeps and saves it, `Esc` (or `q` / `t`) puts the original back.
    fn picker_key(&mut self, key: KeyEvent, selected: usize, original: usize) {
        let count = THEMES.len();
        let new_selected = match key.code {
            KeyCode::Up | KeyCode::Char('k') => (selected + count - 1) % count,
            KeyCode::Down | KeyCode::Char('j') => (selected + 1) % count,
            KeyCode::Enter => {
                let name = THEMES[selected].name;
                self.theme = &THEMES[selected];
                self.config.theme = name.to_string();
                self.mode = Mode::Normal;
                // A failed save is reported, not fatal: the theme still applies this session.
                self.status = Some(match config::save_value(&self.config_path, "theme", name) {
                    Ok(()) => format!("Theme: {name}"),
                    Err(e) => format!("Theme: {name} (not saved: {e:#})"),
                });
                return;
            }
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('t') => {
                self.theme = &THEMES[original];
                self.mode = Mode::Normal;
                return;
            }
            _ => selected,
        };
        self.theme = &THEMES[new_selected];
        self.mode = Mode::ThemePicker {
            selected: new_selected,
            original,
        };
    }

    /// Keys while typing a search. `Enter` keeps the text, `Esc` clears it.
    fn search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter => self.mode = Mode::Normal,
            KeyCode::Esc => {
                self.search.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Backspace => {
                self.search.pop();
                self.scroll_to_top();
            }
            KeyCode::Char(c) => {
                self.search.push(c);
                self.scroll_to_top();
            }
            _ => {}
        }
    }

    /// Scrolls the current view back to its first row, so a changed search shows its first
    /// matches.
    fn scroll_to_top(&mut self) {
        self.scroll[self.view.index()] = 0;
    }

    /// Shows `view`, loading its panels the first time.
    fn switch_to(&mut self, view: View) {
        // Full lines never outlive the visit that asked for them.
        if view != self.view {
            self.set_reveal(false);
        }
        self.view = view;
        self.load_view();
    }

    /// Refreshes the current view's panels if this is its first visit.
    fn load_view(&mut self) {
        let at = self.view.index();
        if !self.loaded[at] {
            self.refresh_view();
        }
    }

    /// Re-reads every panel on the current view (the `r` key).
    fn refresh_view(&mut self) {
        let at = self.view.index();
        for panel in &mut self.panels[at] {
            panel.refresh();
        }
        self.loaded[at] = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain key press.
    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    /// An app whose config lives in a fresh temporary folder named after the test.
    fn app(name: &str) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!("tuxforge-app-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (App::new(Config::default(), dir.join("tuxforge.conf")), dir)
    }

    #[test]
    fn starts_on_overview_with_everforest() {
        let (app, _) = app("start");
        assert_eq!(app.view, View::Overview);
        assert_eq!(app.theme.name, "Everforest");
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn view_keys_letters_numbers_and_tab() {
        let (mut app, _) = app("views");
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(app.view, View::Hardware);
        press(&mut app, KeyCode::Char('5'));
        assert_eq!(app.view, View::Insights);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.view, View::Commands);
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.view, View::Insights);
    }

    #[test]
    fn picker_previews_and_escape_restores() {
        let (mut app, dir) = app("cancel");
        press(&mut app, KeyCode::Char('t'));
        press(&mut app, KeyCode::Down);
        // Moving previews the next theme straight away.
        assert_eq!(app.theme.name, THEMES[1].name);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.theme.name, "Everforest");
        assert_eq!(app.mode, Mode::Normal);
        // Cancelling never writes the config file.
        assert!(!dir.exists());
    }

    #[test]
    fn picker_enter_saves_the_theme() {
        let (mut app, dir) = app("save");
        press(&mut app, KeyCode::Char('t'));
        press(&mut app, KeyCode::Up); // wraps to the last theme
        press(&mut app, KeyCode::Enter);
        let last = THEMES[THEMES.len() - 1].name;
        assert_eq!(app.theme.name, last);
        let saved = Config::load(&dir.join("tuxforge.conf")).unwrap();
        assert_eq!(saved.theme, last);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn search_typing_keeps_view_keys_out() {
        let (mut app, _) = app("search");
        press(&mut app, KeyCode::Char('/'));
        for c in "hi".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        // `h` was typed, not taken as "go to Hardware".
        assert_eq!(app.view, View::Overview);
        assert_eq!(app.search, "hi");
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.search, "h");
        assert_eq!(app.mode, Mode::Normal);
        press(&mut app, KeyCode::Esc);
        assert!(app.search.is_empty());
    }

    #[test]
    fn full_lines_only_on_request_never_in_screenshot_mode_and_not_after_leaving() {
        let (mut app, _) = app("reveal");
        // `f` does nothing outside the Commands view.
        press(&mut app, KeyCode::Char('f'));
        assert!(!app.show_full_lines());
        press(&mut app, KeyCode::Char('c'));
        press(&mut app, KeyCode::Char('f'));
        assert!(app.show_full_lines());
        // Screenshot mode turns them off and refuses to turn them on.
        press(&mut app, KeyCode::Char('x'));
        assert!(!app.show_full_lines());
        press(&mut app, KeyCode::Char('f'));
        assert!(!app.show_full_lines());
        press(&mut app, KeyCode::Char('x'));
        assert!(!app.show_full_lines());
        // Leaving the view turns them off.
        press(&mut app, KeyCode::Char('f'));
        assert!(app.show_full_lines());
        press(&mut app, KeyCode::Char('o'));
        press(&mut app, KeyCode::Char('c'));
        assert!(!app.show_full_lines());
    }

    #[test]
    fn x_toggles_screenshot_mode_and_q_quits() {
        let (mut app, _) = app("misc");
        press(&mut app, KeyCode::Char('x'));
        assert!(app.screenshot);
        press(&mut app, KeyCode::Char('x'));
        assert!(!app.screenshot);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit);
    }

    #[test]
    fn scroll_never_goes_negative_and_is_clamped() {
        let (mut app, _) = app("scroll");
        press(&mut app, KeyCode::Up);
        assert_eq!(app.scroll(), 0);
        for _ in 0..5 {
            press(&mut app, KeyCode::Down);
        }
        app.clamp_scroll(2);
        assert_eq!(app.scroll(), 1);
    }
}
