//! The six views and the keys that switch between them.
//!
//! Like zerohour's main/stats screens, a view is just a value of an enum: switching view is
//! changing which value is current. Each view owns its own list of panels (see
//! [`crate::panel`]), so the views know nothing about each other.

/// One full-screen page of the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    /// Logo, OS, kernel, desktop, uptime, OS age and the CPU, RAM and disk gauges.
    Overview,
    /// CPU per core, GPUs, RAM, drives, network and temperatures.
    Hardware,
    /// Repo, AUR, Flatpak and AppImage lists with counts and search.
    Software,
    /// Pending package and firmware updates.
    Updates,
    /// Backups, failed services, orphan packages, boot time and .pacnew files.
    Insights,
    /// Shell history: top commands and subcommands, alias suggestions, new commands,
    /// recent history and activity.
    Commands,
}

impl View {
    /// Every view, in tab order. `Tab` walks this list; `1`-`6` index it.
    pub const ALL: [View; 6] = [
        View::Overview,
        View::Hardware,
        View::Software,
        View::Updates,
        View::Insights,
        View::Commands,
    ];

    /// The name shown on the tab bar.
    pub fn title(self) -> &'static str {
        match self {
            View::Overview => "Overview",
            View::Hardware => "Hardware",
            View::Software => "Software",
            View::Updates => "Updates",
            View::Insights => "Insights",
            View::Commands => "Commands",
        }
    }

    /// The letter key that jumps to this view. It is also the first letter of the title,
    /// which the tab bar underlines.
    pub fn key(self) -> char {
        match self {
            View::Overview => 'o',
            View::Hardware => 'h',
            View::Software => 's',
            View::Updates => 'u',
            View::Insights => 'i',
            View::Commands => 'c',
        }
    }

    /// This view's position in [`View::ALL`] (0-5).
    pub fn index(self) -> usize {
        View::ALL.iter().position(|&v| v == self).unwrap_or(0)
    }

    /// The view a key jumps to: its letter or its number (`1` = Overview ... `6` = Commands).
    /// `None` for any other key.
    pub fn from_key(c: char) -> Option<View> {
        if let Some(digit) = c.to_digit(10) {
            // `checked_sub` turns '0' into `None` instead of wrapping round.
            return (digit as usize)
                .checked_sub(1)
                .and_then(|i| View::ALL.get(i).copied());
        }
        View::ALL.iter().copied().find(|v| v.key() == c)
    }

    /// The next view, wrapping from Commands back to Overview (the `Tab` key).
    pub fn next(self) -> View {
        View::ALL[(self.index() + 1) % View::ALL.len()]
    }

    /// The previous view, wrapping from Overview to Commands (`Shift+Tab`).
    pub fn prev(self) -> View {
        View::ALL[(self.index() + View::ALL.len() - 1) % View::ALL.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_numbers_pick_the_same_views() {
        for (i, view) in View::ALL.iter().enumerate() {
            assert_eq!(View::from_key(view.key()), Some(*view));
            let digit = char::from_digit(i as u32 + 1, 10).unwrap();
            assert_eq!(View::from_key(digit), Some(*view));
        }
    }

    #[test]
    fn other_keys_pick_nothing() {
        for c in ['0', '7', '9', 'x', 'q', 'O'] {
            assert_eq!(View::from_key(c), None, "{c}");
        }
    }

    #[test]
    fn each_key_is_the_first_letter_of_its_title() {
        for view in View::ALL {
            let first = view.title().chars().next().unwrap().to_ascii_lowercase();
            assert_eq!(first, view.key());
        }
    }

    #[test]
    fn tab_and_shift_tab_wrap_round() {
        assert_eq!(View::Overview.next(), View::Hardware);
        assert_eq!(View::Insights.next(), View::Commands);
        assert_eq!(View::Commands.next(), View::Overview);
        assert_eq!(View::Overview.prev(), View::Commands);
        for view in View::ALL {
            assert_eq!(view.next().prev(), view);
        }
    }
}
