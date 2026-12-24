//! The distro logos shown on the Overview, and how one is picked.
//!
//! **Credit:** the logo art is from fastfetch (https://github.com/fastfetch-cli/fastfetch),
//! MIT licensed, copyright (c) 2021-2023 Linus Dierheimer and (c) 2022-2026 Carter Li.
//! The logos, each in a large and a small size, were taken from fastfetch 2.73.1. The characters are unchanged; only fastfetch's colours were swapped for
//! theme colours.
//! The full licence notice is in CREDITS.md.
//!
//! **Format** (`src/logos/*.txt`): plain lines of art in which `$1`, `$2` and `$3` switch to
//! the logo's first, second and third colour, like fastfetch's own `${c1}` markers. Which
//! theme slot each number uses is set per logo ([`Logo::colors`]), so a logo follows the
//! theme like everything else.
//!
//! **Adding a logo** = add its two `.txt` files and one entry to [`LOGOS`], before Tux.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::os::OsRelease;
use crate::theme::{Rgb, Theme, color};

/// One distro's logo in two sizes.
pub struct Logo {
    /// The distro names this logo is for, matched against os-release's `LOGO`, `ID` and
    /// `ID_LIKE` (lower case).
    pub ids: &'static [&'static str],
    /// The full-size art.
    pub large: &'static str,
    /// The small art, for windows too short for the large one.
    pub small: &'static str,
    /// The theme colours for `$1`, `$2` and `$3`.
    pub colors: fn(&Theme) -> [Rgb; 3],
}

/// Every logo, checked in order. Tux comes last: it is the fallback for any other distro.
pub const LOGOS: &[Logo] = &[
    Logo {
        ids: &["cachyos"],
        large: include_str!("logos/cachyos.txt"),
        small: include_str!("logos/cachyos_small.txt"),
        // fastfetch draws CachyOS in two greens with dark dots; here the main body uses the
        // theme's accent, the highlights its aqua-ish sixth accent, and the dots muted text.
        colors: |t| [t.accents[5], t.accent, t.muted],
    },
    Logo {
        ids: &["debian"],
        large: include_str!("logos/debian.txt"),
        small: include_str!("logos/debian_small.txt"),
        // One swirl, with a few dots picked out.
        colors: |t| [t.accent, t.accents[5], t.muted],
    },
    Logo {
        ids: &["ubuntu"],
        large: include_str!("logos/ubuntu.txt"),
        small: include_str!("logos/ubuntu_small.txt"),
        // The three people and the ring they hold.
        colors: |t| [t.accent, t.accents[5], t.muted],
    },
    Logo {
        ids: &["fedora"],
        large: include_str!("logos/fedora.txt"),
        small: include_str!("logos/fedora_small.txt"),
        // The badge, with a light "f" on it.
        colors: |t| [t.accent, t.fg, t.muted],
    },
    Logo {
        ids: &["opensuse", "suse"],
        large: include_str!("logos/opensuse.txt"),
        small: include_str!("logos/opensuse_small.txt"),
        // The chameleon, inside a ring.
        colors: |t| [t.accent, t.accents[5], t.muted],
    },
    Logo {
        ids: &["linux", "tux"],
        large: include_str!("logos/tux.txt"),
        small: include_str!("logos/tux_small.txt"),
        // Tux: a muted body (fastfetch's black, which would vanish on a dark background), a
        // light belly and eyes, and a yellow beak and feet from the warning slot.
        colors: |t| [t.muted, t.fg, t.warn],
    },
];

/// The logo for this OS: the first entry whose ids include os-release's `LOGO`, then `ID`,
/// then any `ID_LIKE` value. Tux when nothing matches.
pub fn pick(os: &OsRelease) -> &'static Logo {
    let wanted = [os.logo.as_str(), os.id.as_str()]
        .into_iter()
        .chain(os.id_like.iter().map(String::as_str))
        .filter(|name| !name.is_empty());
    for name in wanted {
        if let Some(logo) = LOGOS.iter().find(|l| l.ids.contains(&name)) {
            return logo;
        }
    }
    LOGOS.last().expect("LOGOS always ends with Tux")
}

/// One logo size, parsed: each line is a list of `(colour number 0-2, text)` runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Art {
    /// The lines of runs.
    pub lines: Vec<Vec<(usize, String)>>,
    /// The widest line, in columns.
    pub width: u16,
}

impl Art {
    /// Parses the `$1`/`$2`/`$3` markup. Text before the first marker uses colour 1.
    pub fn parse(text: &str) -> Art {
        let mut lines = Vec::new();
        let mut width = 0;
        for raw in text.lines() {
            let mut runs: Vec<(usize, String)> = Vec::new();
            let mut colour = 0;
            let mut chars = raw.chars().peekable();
            let mut columns = 0;
            while let Some(c) = chars.next() {
                // `$` followed by 1-3 switches colour; any other `$` is ordinary art.
                if c == '$'
                    && let Some(n) = chars.peek().and_then(|d| d.to_digit(10))
                    && (1..=3).contains(&n)
                {
                    chars.next();
                    colour = n as usize - 1;
                    continue;
                }
                // Start a new run when the colour changes, else extend the current one.
                match runs.last_mut() {
                    Some((last, text)) if *last == colour => text.push(c),
                    _ => runs.push((colour, c.to_string())),
                }
                columns += 1;
            }
            width = width.max(columns);
            lines.push(runs);
        }
        Art {
            lines,
            width: u16::try_from(width).unwrap_or(u16::MAX),
        }
    }

    /// How many rows the art takes.
    pub fn height(&self) -> u16 {
        u16::try_from(self.lines.len()).unwrap_or(u16::MAX)
    }

    /// The art as coloured lines, using `colors` for `$1`-`$3`.
    pub fn to_lines(&self, colors: [Rgb; 3]) -> Vec<Line<'static>> {
        self.lines
            .iter()
            .map(|runs| {
                Line::from(
                    runs.iter()
                        .map(|(n, text)| {
                            Span::styled(text.clone(), Style::new().fg(color(colors[*n])))
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::THEMES;

    /// The art with its markers removed.
    fn plain(art: &Art) -> Vec<String> {
        art.lines
            .iter()
            .map(|runs| runs.iter().map(|(_, t)| t.as_str()).collect())
            .collect()
    }

    #[test]
    fn markup_switches_colours() {
        let art = Art::parse("ab$2cd$3e\n$1x$9");
        assert_eq!(
            art.lines[0],
            vec![(0, "ab".into()), (1, "cd".into()), (2, "e".into())]
        );
        // `$9` isn't a marker, so it stays as art.
        assert_eq!(art.lines[1], vec![(0, "x$9".into())]);
        assert_eq!(art.width, 5);
    }

    #[test]
    fn logo_files_parse_to_the_expected_sizes() {
        let sizes: Vec<(u16, u16)> = LOGOS
            .iter()
            .flat_map(|l| [Art::parse(l.large), Art::parse(l.small)])
            .map(|a| (a.width, a.height()))
            .collect();
        // Large then small: CachyOS, Debian, Ubuntu, Fedora, openSUSE and Tux.
        assert_eq!(
            sizes,
            [
                [(54, 22), (24, 11)],
                [(27, 17), (9, 6)],
                [(43, 20), (22, 11)],
                [(38, 19), (16, 9)],
                [(38, 18), (11, 7)],
                [(21, 12), (10, 7)],
            ]
            .concat()
        );
    }

    #[test]
    fn no_marker_is_left_in_the_art() {
        for logo in LOGOS {
            for art in [Art::parse(logo.large), Art::parse(logo.small)] {
                for line in plain(&art) {
                    for n in 1..=3 {
                        assert!(!line.contains(&format!("${n}")), "{line:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn picks_cachyos_by_id_and_tux_otherwise() {
        let cachy = OsRelease::parse("ID=cachyos\nID_LIKE=arch\n");
        assert!(pick(&cachy).ids.contains(&"cachyos"));
        let by_logo = OsRelease::parse("ID=custom\nLOGO=cachyos\n");
        assert!(pick(&by_logo).ids.contains(&"cachyos"));
        let derived = OsRelease::parse("ID=mydistro\nID_LIKE=\"cachyos arch\"\n");
        assert!(pick(&derived).ids.contains(&"cachyos"));
        // By ID, or by what a distro is based on.
        for (text, id) in [
            ("ID=debian\n", "debian"),
            ("ID=ubuntu\nID_LIKE=debian\nLOGO=ubuntu-logo\n", "ubuntu"),
            ("ID=fedora\nLOGO=fedora-logo-icon\n", "fedora"),
            ("ID=opensuse-leap\nID_LIKE=\"suse opensuse\"\n", "opensuse"),
        ] {
            assert!(pick(&OsRelease::parse(text)).ids.contains(&id), "{text}");
        }
        let other = OsRelease::parse("ID=slackware\n");
        assert!(pick(&other).ids.contains(&"tux"));
        assert!(pick(&OsRelease::default()).ids.contains(&"tux"));
    }

    #[test]
    fn every_theme_has_the_accents_the_logos_use() {
        for theme in THEMES {
            for logo in LOGOS {
                let _ = (logo.colors)(theme); // would panic on a missing accent
            }
        }
    }
}
