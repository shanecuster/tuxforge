//! Screenshot mode: hiding private details before they reach the screen.
//!
//! Panels never decide for themselves whether to show an IP address, MAC address, serial
//! number or hostname. They pass the value and its [`Private`] kind through [`shown`], which
//! swaps it for a placeholder while screenshot mode (`x`) is on. Keeping the rule in one
//! place means a new panel can't forget it.

use std::borrow::Cow;

/// The kinds of value screenshot mode hides. The kind picks the placeholder text, so a
/// hidden IP still reads as an IP in the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Private {
    /// The machine's hostname.
    Hostname,
    /// An IPv4 or IPv6 address.
    Ip,
    /// A network card's MAC address.
    Mac,
    /// A drive, memory module or board serial number.
    Serial,
}

impl Private {
    /// The text shown in place of a hidden value.
    pub fn placeholder(self) -> &'static str {
        match self {
            Private::Hostname => "hidden-host",
            Private::Ip => "•••.•••.•••.•••",
            Private::Mac => "••:••:••:••:••:••",
            Private::Serial => "••••••••",
        }
    }
}

/// `value` as it should appear on screen: unchanged normally, or the kind's placeholder in
/// screenshot mode. `Cow` avoids copying the string in the common, non-hidden case.
pub fn shown(value: &str, kind: Private, screenshot: bool) -> Cow<'_, str> {
    if screenshot {
        Cow::Borrowed(kind.placeholder())
    } else {
        Cow::Borrowed(value)
    }
}

/// This machine's hostname from the kernel, or `None` if it can't be read.
pub fn hostname() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_pass_through_outside_screenshot_mode() {
        assert_eq!(shown("box", Private::Hostname, false), "box");
    }

    #[test]
    fn screenshot_mode_hides_every_kind() {
        for kind in [
            Private::Hostname,
            Private::Ip,
            Private::Mac,
            Private::Serial,
        ] {
            let out = shown("secret-value", kind, true);
            assert!(!out.contains("secret"), "{kind:?}");
            assert_eq!(out, kind.placeholder());
        }
    }
}
