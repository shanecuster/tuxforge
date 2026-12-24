//! The `tuxforge` command: set up the terminal, run the draw/key loop, put the terminal back.

use std::io::stdout;
use std::time::{Duration, Instant};

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::{
    event::{self, Event, KeyEventKind},
    execute,
    terminal::SetTitle,
};

use tuxforge::{app::App, config, ui};

/// How often live panels update while nothing is pressed.
const TICK: Duration = Duration::from_secs(1);

/// The text `--help` prints.
const USAGE: &str = "\
tuxforge: a terminal dashboard for your Linux PC

Usage: tuxforge [--help | --version]

Keys:  o h s u i c (or 1-6, Tab) views   t theme   r refresh
       / search   x screenshot mode   j/k scroll   q quit
       f full history lines (Commands view)

Settings: ~/.config/tuxforge/tuxforge.conf
Logo art: fastfetch (MIT licence), see CREDITS.md";

fn main() -> Result<()> {
    // Tiny command-line handling: only `--help` and `--version`, anything else is an error.
    if let Some(arg) = std::env::args().nth(1) {
        match arg.as_str() {
            "-h" | "--help" => println!("{USAGE}"),
            "-V" | "--version" => println!("tuxforge {}", env!("CARGO_PKG_VERSION")),
            _ => anyhow::bail!("unknown argument {arg:?}\n\n{USAGE}"),
        }
        return Ok(());
    }

    // Read the settings before touching the terminal, so a bad file prints a normal error.
    let config_path = config::default_path();
    let config = config::Config::load(&config_path)?;
    let mut app = App::new(config, config_path);

    // Name the terminal tab "tuxforge" so it's easy to find among other tabs, the same way
    // tuxwire, zerohour and timesink do. It runs after argument handling, so `--help`
    // leaves the tab name alone.
    execute!(stdout(), SetTitle("tuxforge"))?;

    // `ratatui::init` enters raw mode and the alternate screen, and installs a panic hook
    // that restores the terminal even if drawing panics.
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    result
}

/// The main loop: draw, then wait for a key or the next tick, until the app asks to quit.
fn run(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let mut last_tick = Instant::now();
    while !app.should_quit {
        terminal.draw(|frame| ui::draw(frame, app))?;

        // Wait for input, but no longer than the time left until the next tick.
        let timeout = TICK.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            // Only key presses count; releases and repeats (sent by some terminals) are
            // ignored. Resizes need nothing: the next draw uses the new size.
            if let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                app.handle_key(key);
            }
        }
        if last_tick.elapsed() >= TICK {
            app.tick();
            last_tick = Instant::now();
        }
    }
    Ok(())
}
