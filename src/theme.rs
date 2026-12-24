//! Colour themes: named colour "slots" and the built-in palettes.
//!
//! Screens never use raw colours for chrome (text, borders, highlights). They ask for a slot
//! ("the muted colour", "the warning colour") and the current theme decides the real RGB value,
//! so switching themes is only a matter of swapping which [`Theme`] is current.
//!
//! Each theme also carries its own list of accent colours for charts (see
//! [`Theme::category_color`]), so graphs and bars match the rest of the screen. Within one
//! theme a series always keeps the same colour; a test checks that no two of the first twelve
//! look alike, so neighbouring bars can always be told apart.
//!
//! Copied from timesink's `theme.rs`, so the names, slots and values match timesink and
//! tuxwire. Colours are plain RGB bytes here; [`color`] turns one into a ratatui colour.
//!
//! **Adding a theme = adding ONE entry to [`THEMES`].** The picker, the config file and
//! the tests all read that list.

use ratatui::style::Color;

/// Converts a theme colour into the 24-bit colour ratatui draws with.
pub fn color(rgb: Rgb) -> Color {
    Color::Rgb(rgb.0, rgb.1, rgb.2)
}

/// A 24-bit colour: red, green, blue, each 0-255.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// Builds a colour from a hex number such as `0x2d353b` (the digits of CSS `#2d353b`),
    /// so palettes can be copied straight from a theme's official page.
    ///
    /// `const fn` lets [`THEMES`] be a compile-time constant. `>>` shifts bits right and
    /// `& 0xff` keeps the lowest 8 bits, which pulls out one channel at a time.
    pub const fn hex(value: u32) -> Rgb {
        Rgb(
            ((value >> 16) & 0xff) as u8,
            ((value >> 8) & 0xff) as u8,
            (value & 0xff) as u8,
        )
    }

    /// The colour a fraction `t` of the way from `self` to `other` (0.0 = self, 1.0 = other).
    /// Used for gradients: the title sparkline and the heat-map cells.
    pub fn lerp(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        // Mix one channel: start + (end - start) * t, rounded back into 0..=255.
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Rgb(
            mix(self.0, other.0),
            mix(self.1, other.1),
            mix(self.2, other.2),
        )
    }
}

/// One complete theme: a name plus a colour for every slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Display name, also what is saved in `tuxforge.conf`.
    pub name: &'static str,
    /// Background of the whole screen.
    pub bg: Rgb,
    /// Normal text.
    pub fg: Rgb,
    /// Quiet text: key hints, axis labels, empty-state messages.
    pub muted: Rgb,
    /// Box borders and empty bar tracks.
    pub border: Rgb,
    /// Highlights: the selected tab, the title, the start of the graph gradients.
    pub accent: Rgb,
    /// The far end of the gradients (the theme's orange, or yellow where the accent is
    /// already orange).
    pub banner_end: Rgb,
    /// A faint "fill" colour: the selected picker row and empty heat-map cells.
    pub selection: Rgb,
    /// Good: healthy values, low usage, the bright end of the heat map.
    pub ok: Rgb,
    /// Attention: gauges getting full, pending updates.
    pub warn: Rgb,
    /// Problems: nearly full gauges, failed services, hot sensors.
    pub danger: Rgb,
    /// The theme's own accent colours, ordered so that neighbours differ the most
    /// (blue, orange, green, purple, ...). They colour chart series and bars.
    /// Fewer than 12 is fine: see [`Theme::category_color`] for how extra slots are made.
    pub accents: &'static [Rgb],
    /// Each card's own colour, in [`Card`] order, for its border, title, names and graph
    /// gradients. Picked from the theme's own palette (or blends of two of its colours) so
    /// that no two look alike and none reads as the green, yellow or red that only ever mean
    /// health and load. A test checks all of that for every theme.
    pub cards: [Rgb; 6],
}

/// The cards that have their own colour. Graph cards use the colour of the matching
/// Hardware card (the CPU graph is the CPU colour). On the Overview, the System card takes
/// the GPUs colour and Usage the Drives colour, so its six cards all differ; Usage's rows
/// use the CPU, Memory and Drives colours, so the views match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// The CPU card, and CPU rows elsewhere.
    Cpu,
    /// The GPUs card.
    Gpus,
    /// The Memory card, and RAM rows elsewhere.
    Memory,
    /// The Drives card, and disk rows elsewhere.
    Drives,
    /// The Network card.
    Network,
    /// The Temperatures card.
    Temperatures,
    /// The Software view's Repo packages card (shares the CPU slot).
    Repo,
    /// The Software view's AUR and foreign card (shares the GPUs slot).
    Foreign,
    /// The Software view's Flatpaks card (shares the Memory slot).
    Flatpak,
    /// The Software view's AppImages card (shares the Drives slot).
    AppImage,
    /// The Software view's Largest packages card (shares the Network slot).
    Largest,
    /// The Software view's Install history card (shares the Temperatures slot).
    Installs,
    /// The Software view's Kernel card: a light tint of the Drives slot, since that view's
    /// other cards use all six slots (see [`Theme::card`]).
    Kernel,
    /// The Updates view's Repo updates card (shares the CPU slot).
    RepoUpdates,
    /// The Updates view's AUR updates card (shares the GPUs slot).
    AurUpdates,
    /// The Updates view's Flatpak updates card (shares the Memory slot).
    FlatpakUpdates,
    /// The Updates view's Firmware card (shares the Drives slot).
    Firmware,
    /// The Updates view's Status card (shares the Network slot).
    Pending,
    /// The Updates view's Upgrade history card (shares the Temperatures slot).
    Upgrades,
    /// The Insights view's Boot time card (shares the CPU slot).
    Boot,
    /// The Insights view's Failed services card (shares the GPUs slot).
    FailedUnits,
    /// The Insights view's Orphans card (shares the Memory slot).
    Orphans,
    /// The Insights view's Backups card (shares the Drives slot).
    Backups,
    /// The Insights view's .pacnew files card (shares the Network slot).
    Pacnew,
    /// The Insights view's Snapshots card (shares the Temperatures slot).
    Snapshots,
    /// The Commands view's Top commands card (shares the CPU slot).
    Commands,
    /// The Commands view's Top subcommands card (shares the GPUs slot).
    Subcommands,
    /// The Commands view's Alias suggestions card (shares the Memory slot).
    Aliases,
    /// The Commands view's New this week card (shares the Drives slot).
    NewCommands,
    /// The Commands view's Recent history card (shares the Network slot).
    History,
    /// The Commands view's Shell activity card (shares the Temperatures slot).
    Activity,
}

impl Card {
    /// Which of the six colour slots in [`Theme::cards`] the card uses. Cards on different
    /// views share slots; cards on the same view never do, except that the Kernel card uses
    /// a tint of its slot.
    pub const fn slot(self) -> usize {
        match self {
            Card::Cpu | Card::Repo | Card::RepoUpdates | Card::Boot | Card::Commands => 0,
            Card::Gpus
            | Card::Foreign
            | Card::AurUpdates
            | Card::FailedUnits
            | Card::Subcommands => 1,
            Card::Memory | Card::Flatpak | Card::FlatpakUpdates | Card::Orphans | Card::Aliases => {
                2
            }
            Card::Drives
            | Card::AppImage
            | Card::Kernel
            | Card::Firmware
            | Card::Backups
            | Card::NewCommands => 3,
            Card::Network | Card::Largest | Card::Pending | Card::Pacnew | Card::History => 4,
            Card::Temperatures
            | Card::Installs
            | Card::Upgrades
            | Card::Snapshots
            | Card::Activity => 5,
        }
    }

    /// The six cards that own a colour slot, in the order of [`Theme::cards`].
    pub const ALL: [Card; 6] = [
        Card::Cpu,
        Card::Gpus,
        Card::Memory,
        Card::Drives,
        Card::Network,
        Card::Temperatures,
    ];
}

/// The default theme (the owner's favourite, as in tuxwire and zerohour).
pub const DEFAULT_THEME: &str = "Everforest";

/// Every built-in theme. The first entry is the default and the picker order.
pub const THEMES: &[Theme] = &[
    // https://github.com/sainnhe/everforest (dark, medium contrast)
    Theme {
        name: "Everforest",
        bg: Rgb::hex(0x2d353b),
        fg: Rgb::hex(0xd3c6aa),
        muted: Rgb::hex(0x9aa79d),
        border: Rgb::hex(0x56635f),
        accent: Rgb::hex(0xa7c080),
        banner_end: Rgb::hex(0xe69875),
        selection: Rgb::hex(0x3d484d),
        ok: Rgb::hex(0xa7c080),
        warn: Rgb::hex(0xdbbc7f),
        danger: Rgb::hex(0xe67e80),
        accents: &[
            Rgb::hex(0x7fbbb3),
            Rgb::hex(0xe69875),
            Rgb::hex(0xa7c080),
            Rgb::hex(0xd699b6),
            Rgb::hex(0xdbbc7f),
            Rgb::hex(0x83c092),
            Rgb::hex(0xe67e80),
        ],
        // Card colours: blue, orange, purple, aqua; deep blue and magenta from Everforest's light palette.
        cards: [
            Rgb::hex(0x7fbbb3),
            Rgb::hex(0xe69875),
            Rgb::hex(0xd699b6),
            Rgb::hex(0x83c092),
            Rgb::hex(0x3a94c5),
            Rgb::hex(0xdf69ba),
        ],
    },
    // https://draculatheme.com/contribute
    Theme {
        name: "Dracula",
        bg: Rgb::hex(0x282a36),
        fg: Rgb::hex(0xf8f8f2),
        muted: Rgb::hex(0x8a96c4),
        border: Rgb::hex(0x6272a4),
        accent: Rgb::hex(0xbd93f9),
        banner_end: Rgb::hex(0xffb86c),
        selection: Rgb::hex(0x343746),
        ok: Rgb::hex(0x50fa7b),
        warn: Rgb::hex(0xf1fa8c),
        danger: Rgb::hex(0xff5555),
        accents: &[
            Rgb::hex(0x8be9fd),
            Rgb::hex(0xffb86c),
            Rgb::hex(0x50fa7b),
            Rgb::hex(0xbd93f9),
            Rgb::hex(0xf1fa8c),
            Rgb::hex(0xff79c6),
            Rgb::hex(0xff5555),
        ],
        // Card colours: cyan, orange, purple, pink, comment blue, and a cyan-purple blend.
        cards: [
            Rgb::hex(0x8be9fd),
            Rgb::hex(0xffb86c),
            Rgb::hex(0xbd93f9),
            Rgb::hex(0xff79c6),
            Rgb::hex(0x6272a4),
            Rgb::hex(0xa4befb),
        ],
    },
    // https://github.com/morhetz/gruvbox (dark)
    Theme {
        name: "Gruvbox",
        bg: Rgb::hex(0x282828),
        fg: Rgb::hex(0xebdbb2),
        muted: Rgb::hex(0xa89984),
        border: Rgb::hex(0x665c54),
        accent: Rgb::hex(0xfe8019),
        banner_end: Rgb::hex(0xfabd2f), // yellow: Gruvbox's accent is already orange
        selection: Rgb::hex(0x3c3836),
        ok: Rgb::hex(0xb8bb26),
        warn: Rgb::hex(0xfabd2f),
        danger: Rgb::hex(0xfb4934),
        accents: &[
            Rgb::hex(0x83a598),
            Rgb::hex(0xfe8019),
            Rgb::hex(0xb8bb26),
            Rgb::hex(0xd3869b),
            Rgb::hex(0xfabd2f),
            Rgb::hex(0x8ec07c),
            Rgb::hex(0xfb4934),
        ],
        // Card colours: blue, orange, purple, aqua, and the darker blue and purple.
        cards: [
            Rgb::hex(0x83a598),
            Rgb::hex(0xfe8019),
            Rgb::hex(0xd3869b),
            Rgb::hex(0x8ec07c),
            Rgb::hex(0x458588),
            Rgb::hex(0xb16286),
        ],
    },
    // https://catppuccin.com/palette (Mocha)
    Theme {
        name: "Catppuccin Mocha",
        bg: Rgb::hex(0x1e1e2e),
        fg: Rgb::hex(0xcdd6f4),
        muted: Rgb::hex(0x9399b2),
        border: Rgb::hex(0x585b70),
        accent: Rgb::hex(0xcba6f7),
        banner_end: Rgb::hex(0xfab387),
        selection: Rgb::hex(0x313244),
        ok: Rgb::hex(0xa6e3a1),
        warn: Rgb::hex(0xf9e2af),
        danger: Rgb::hex(0xf38ba8),
        accents: &[
            Rgb::hex(0x89b4fa),
            Rgb::hex(0xfab387),
            Rgb::hex(0xa6e3a1),
            Rgb::hex(0xcba6f7),
            Rgb::hex(0xf9e2af),
            Rgb::hex(0x94e2d5),
            Rgb::hex(0xf38ba8),
            Rgb::hex(0xf5c2e7),
        ],
        // Card colours: blue, peach, mauve, teal, pink, sapphire.
        cards: [
            Rgb::hex(0x89b4fa),
            Rgb::hex(0xfab387),
            Rgb::hex(0xcba6f7),
            Rgb::hex(0x94e2d5),
            Rgb::hex(0xf5c2e7),
            Rgb::hex(0x74c7ec),
        ],
    },
    // https://www.nordtheme.com/docs/colors-and-palettes
    Theme {
        name: "Nord",
        bg: Rgb::hex(0x2e3440),
        fg: Rgb::hex(0xd8dee9),
        muted: Rgb::hex(0xa3aec6),
        border: Rgb::hex(0x4c566a),
        accent: Rgb::hex(0x81a1c1),
        banner_end: Rgb::hex(0xd08770),
        selection: Rgb::hex(0x3b4252),
        ok: Rgb::hex(0xa3be8c),
        warn: Rgb::hex(0xebcb8b),
        danger: Rgb::hex(0xbf616a),
        accents: &[
            Rgb::hex(0x81a1c1),
            Rgb::hex(0xd08770),
            Rgb::hex(0xa3be8c),
            Rgb::hex(0xb48ead),
            Rgb::hex(0xebcb8b),
            Rgb::hex(0x8fbcbb),
            Rgb::hex(0xbf616a),
        ],
        // Card colours: frost blue, orange, purple, frost teal, dark frost blue, and a light purple.
        cards: [
            Rgb::hex(0x81a1c1),
            Rgb::hex(0xd08770),
            Rgb::hex(0xb48ead),
            Rgb::hex(0x8fbcbb),
            Rgb::hex(0x5e81ac),
            Rgb::hex(0xd2bbcd),
        ],
    },
    // https://ethanschoonover.com/solarized/ (dark)
    Theme {
        name: "Solarized Dark",
        bg: Rgb::hex(0x002b36),
        fg: Rgb::hex(0x93a1a1),
        muted: Rgb::hex(0x839496),
        border: Rgb::hex(0x586e75),
        accent: Rgb::hex(0x268bd2),
        banner_end: Rgb::hex(0xcb4b16),
        selection: Rgb::hex(0x073642),
        ok: Rgb::hex(0x859900),
        warn: Rgb::hex(0xb58900),
        danger: Rgb::hex(0xdc322f),
        accents: &[
            Rgb::hex(0x268bd2),
            Rgb::hex(0xcb4b16),
            Rgb::hex(0x859900),
            Rgb::hex(0x6c71c4),
            Rgb::hex(0xb58900),
            Rgb::hex(0x2aa198),
            Rgb::hex(0xdc322f),
            Rgb::hex(0xd33682),
        ],
        // Card colours: blue, magenta, violet, cyan, a light blue, and a magenta-violet blend.
        cards: [
            Rgb::hex(0x268bd2),
            Rgb::hex(0xd33682),
            Rgb::hex(0x6c71c4),
            Rgb::hex(0x2aa198),
            Rgb::hex(0x67aedf),
            Rgb::hex(0xa054a3),
        ],
    },
    // https://github.com/folke/tokyonight.nvim (night)
    Theme {
        name: "Tokyo Night",
        bg: Rgb::hex(0x1a1b26),
        fg: Rgb::hex(0xc0caf5),
        muted: Rgb::hex(0x8089b3),
        border: Rgb::hex(0x3b4261),
        accent: Rgb::hex(0x7aa2f7),
        banner_end: Rgb::hex(0xff9e64),
        selection: Rgb::hex(0x24283b),
        ok: Rgb::hex(0x9ece6a),
        warn: Rgb::hex(0xe0af68),
        danger: Rgb::hex(0xf7768e),
        accents: &[
            Rgb::hex(0x7aa2f7),
            Rgb::hex(0xff9e64),
            Rgb::hex(0x9ece6a),
            Rgb::hex(0xbb9af7),
            Rgb::hex(0xe0af68),
            Rgb::hex(0x73daca),
            Rgb::hex(0xf7768e),
            Rgb::hex(0x7dcfff),
        ],
        // Card colours: blue, orange, magenta, teal, cyan, and a light magenta.
        cards: [
            Rgb::hex(0x7aa2f7),
            Rgb::hex(0xff9e64),
            Rgb::hex(0xbb9af7),
            Rgb::hex(0x73daca),
            Rgb::hex(0x7dcfff),
            Rgb::hex(0xd6c2fa),
        ],
    },
    // https://catppuccin.com/palette (Macchiato, tuxwire's current look)
    Theme {
        name: "Catppuccin Macchiato",
        bg: Rgb::hex(0x24273a),
        fg: Rgb::hex(0xcad3f5),
        muted: Rgb::hex(0x939ab7),
        border: Rgb::hex(0x494d64),
        accent: Rgb::hex(0x8aadf4),
        banner_end: Rgb::hex(0xf5a97f),
        selection: Rgb::hex(0x363a4f),
        ok: Rgb::hex(0xa6da95),
        warn: Rgb::hex(0xeed49f),
        danger: Rgb::hex(0xed8796),
        accents: &[
            Rgb::hex(0x8aadf4),
            Rgb::hex(0xf5a97f),
            Rgb::hex(0xa6da95),
            Rgb::hex(0xc6a0f6),
            Rgb::hex(0xeed49f),
            Rgb::hex(0x8bd5ca),
            Rgb::hex(0xed8796),
            Rgb::hex(0xf5bde6),
        ],
        // Card colours: blue, peach, mauve, teal, pink, sapphire.
        cards: [
            Rgb::hex(0x8aadf4),
            Rgb::hex(0xf5a97f),
            Rgb::hex(0xc6a0f6),
            Rgb::hex(0x8bd5ca),
            Rgb::hex(0xf5bde6),
            Rgb::hex(0x7dc4e4),
        ],
    },
];

impl Theme {
    /// The colour of `card`: its slot's colour, or for the Kernel card (the seventh on its
    /// view) that colour lightened until it's clearly different in every theme.
    pub fn card(&self, card: Card) -> Rgb {
        let slot = self.cards[card.slot()];
        match card {
            Card::Kernel => slot.lerp(Rgb(255, 255, 255), 0.6),
            _ => slot,
        }
    }

    /// The colour of the category at `index` (its place in the config order); `None` is the
    /// quiet "Other" colour.
    ///
    /// The first slots are the theme's own accents. When a theme has fewer than the 12 an
    /// ordinary setup needs, further slots are made from the same accents: deepened
    /// toward the background or lightened toward white, alternating along the
    /// list so neighbouring hues differ in lightness. A setup with more than three
    /// times the number of accents simply starts the cycle again.
    pub fn category_color(&self, index: Option<usize>) -> Rgb {
        let Some(i) = index else {
            return self.muted.lerp(self.bg, 0.30);
        };
        let base = self.accents.len();
        let (round, k) = ((i / base) % 3, i % base);
        let accent = self.accents[k];
        // Variants alternate deep / light along the accent list, so two variants of
        // neighbouring hues never share a lightness (deep orange next to deep yellow
        // would be hard to tell apart).
        let deep = accent.lerp(self.bg, 0.40);
        let light = accent.lerp(Rgb(255, 255, 255), 0.35);
        match round {
            0 => accent,
            // A deepened colour that would sink into the background is lightened instead.
            _ if (k + round) % 2 == 0 && contrast(deep, self.bg) >= 2.5 => deep,
            _ => light,
        }
    }
}

/// Looks a theme up by name, ignoring upper/lower case. `None` if there is no such theme.
pub fn find(name: &str) -> Option<&'static Theme> {
    THEMES
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(name.trim()))
}

/// The theme to use for a saved name: the named one, or the default if the name is unknown
/// (for example a theme that was removed in a later version).
pub fn find_or_default(name: &str) -> &'static Theme {
    find(name).unwrap_or(&THEMES[0])
}

/// The position of the named theme in [`THEMES`] (ignoring case), or 0 (the default) if
/// there is no such theme. The picker uses positions to move up and down the list.
pub fn index_of(name: &str) -> usize {
    THEMES
        .iter()
        .position(|t| t.name.eq_ignore_ascii_case(name.trim()))
        .unwrap_or(0)
}

/// The relative luminance of a colour (0 = black, 1 = white), as defined by WCAG.
/// Used by the tests to check that text is readable on every background.
pub fn luminance(c: Rgb) -> f64 {
    // Convert one 8-bit channel to linear light.
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// A colour in CIELAB (lightness, green-red, blue-yellow), where straight-line distance
/// roughly matches how different two colours look. Used by the tests on card colours.
pub fn lab(c: Rgb) -> (f64, f64, f64) {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (lin(c.0), lin(c.1), lin(c.2));
    // sRGB to XYZ, scaled by the D65 white point.
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    };
    (
        116.0 * f(y) - 16.0,
        500.0 * (f(x) - f(y)),
        200.0 * (f(y) - f(z)),
    )
}

/// WCAG contrast ratio between two colours (1 = identical, 21 = black on white).
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_first_and_names_are_unique() {
        assert_eq!(THEMES[0].name, DEFAULT_THEME);
        for (i, a) in THEMES.iter().enumerate() {
            for b in &THEMES[i + 1..] {
                assert_ne!(a.name, b.name, "duplicate theme name");
            }
        }
    }

    #[test]
    fn hex_splits_channels() {
        assert_eq!(Rgb::hex(0x2d353b), Rgb(0x2d, 0x35, 0x3b));
    }

    #[test]
    fn lerp_hits_both_ends_and_the_middle() {
        let (a, b) = (Rgb(0, 0, 0), Rgb(200, 100, 50));
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
        assert_eq!(a.lerp(b, 0.5), Rgb(100, 50, 25));
        // Out-of-range fractions are clamped.
        assert_eq!(a.lerp(b, 9.0), b);
    }

    #[test]
    fn find_ignores_case_and_unknown_falls_back() {
        assert_eq!(find("  nord ").unwrap().name, "Nord");
        assert!(find("nope").is_none());
        assert_eq!(find_or_default("nope").name, DEFAULT_THEME);
    }

    #[test]
    fn index_of_finds_each_theme_and_falls_back_to_the_default() {
        for (i, t) in THEMES.iter().enumerate() {
            assert_eq!(index_of(&t.name.to_uppercase()), i);
        }
        assert_eq!(index_of("nope"), 0);
    }

    #[test]
    fn there_are_eight_themes() {
        assert_eq!(THEMES.len(), 8);
    }

    #[test]
    fn text_is_readable_on_every_background() {
        for t in THEMES {
            assert!(contrast(t.fg, t.bg) >= 5.0, "{}: fg on bg", t.name);
            // Muted text carries the key hints, so it must stay comfortably readable.
            assert!(contrast(t.muted, t.bg) >= 4.5, "{}: muted on bg", t.name);
            assert!(contrast(t.accent, t.bg) >= 3.0, "{}: accent on bg", t.name);
            assert!(contrast(t.banner_end, t.bg) >= 3.0, "{}: end on bg", t.name);
            // Borders only need to be visible, not read.
            assert!(contrast(t.border, t.bg) >= 1.5, "{}: border on bg", t.name);
        }
    }

    /// Straight-line distance between two colours in RGB space (0 = identical).
    fn distance(a: Rgb, b: Rgb) -> f64 {
        let d = |x: u8, y: u8| (f64::from(x) - f64::from(y)).powi(2);
        (d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2)).sqrt()
    }

    #[test]
    fn the_first_twelve_category_colours_are_all_different_in_every_theme() {
        for t in THEMES {
            let colours: Vec<Rgb> = (0..12).map(|i| t.category_color(Some(i))).collect();
            for (i, a) in colours.iter().enumerate() {
                for (j, b) in colours.iter().enumerate().skip(i + 1) {
                    assert!(
                        distance(*a, *b) >= 28.0,
                        "{}: slots {i} and {j} are too alike ({a:?} vs {b:?})",
                        t.name
                    );
                }
                // Each must also stand out from the background, and from the "Other" grey.
                assert!(contrast(*a, t.bg) >= 2.2, "{}: slot {i} on bg", t.name);
                assert!(
                    distance(*a, t.category_color(None)) >= 18.0,
                    "{}: slot {i} looks like Other",
                    t.name
                );
            }
        }
    }

    /// How different two colours look (CIE76 distance in Lab; about 2.3 is just noticeable).
    fn delta_e(a: Rgb, b: Rgb) -> f64 {
        let (x, y) = (lab(a), lab(b));
        ((x.0 - y.0).powi(2) + (x.1 - y.1).powi(2) + (x.2 - y.2).powi(2)).sqrt()
    }

    /// A colour's hue angle in degrees and its chroma (how colourful it is).
    fn hue_chroma(c: Rgb) -> (f64, f64) {
        let (_, a, b) = lab(c);
        (b.atan2(a).to_degrees().rem_euclid(360.0), a.hypot(b))
    }

    #[test]
    fn card_colours_differ_and_never_look_like_status_colours() {
        for t in THEMES {
            // The six slots, then the Kernel card's tint.
            let cards: Vec<Rgb> = t.cards.into_iter().chain([t.card(Card::Kernel)]).collect();
            for (i, a) in cards.iter().enumerate() {
                // Readable as text and borders on the background.
                assert!(contrast(*a, t.bg) >= 3.0, "{}: card {i} contrast", t.name);
                // Clearly different from every other card.
                for (j, b) in cards.iter().enumerate().skip(i + 1) {
                    // 13 is clearly visible; Nord's tight palette needs its two frost blues.
                    assert!(
                        delta_e(*a, *b) >= 13.0,
                        "{}: cards {i} and {j} too alike",
                        t.name
                    );
                }
                // Not the hue of green, yellow or red, which only mean health and load.
                let (hue, chroma) = hue_chroma(*a);
                for status in [t.ok, t.warn, t.danger] {
                    let (status_hue, _) = hue_chroma(status);
                    let gap = (hue - status_hue)
                        .abs()
                        .min(360.0 - (hue - status_hue).abs());
                    assert!(
                        chroma < 15.0 || gap >= 20.0,
                        "{}: card {i} looks like a status colour",
                        t.name
                    );
                }
            }
        }
    }

    #[test]
    fn card_lookup_follows_the_enum_order() {
        let t = &THEMES[0];
        for (i, card) in Card::ALL.iter().enumerate() {
            assert_eq!(t.card(*card), t.cards[i]);
        }
    }

    #[test]
    fn heat_map_ends_are_distinguishable() {
        for t in THEMES {
            assert!(contrast(t.ok, t.selection) >= 3.0, "{}: heat range", t.name);
        }
    }
}
