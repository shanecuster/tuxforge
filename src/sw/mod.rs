//! Readers for the Software view: the kernel, installed packages, Flatpaks and AppImages.
//!
//! - [`manager`]: the distro's package manager: installed packages and the repo each comes
//!   from, the install history, orphans and updates. [`pacman`], [`apt`], [`dnf`] and
//!   [`zypper`] do the work ([`rpm`] is what the last two share).
//! - [`flatpak`]: installed Flatpak apps and the runtime count, from `flatpak list`.
//! - [`kernel`]: running and installed kernels, scheduler, build options, boot parameters.
//! - [`appimage`]: AppImages found in the usual folders and in `.desktop` launchers.
//!
//! Everything here is slow-ish (a few hundred milliseconds in all), so [`load`] gathers it
//! in one go and the panels run it in a background task.
//!
//! Also here: [`find`], the case-insensitive match the `/` search uses, which reports
//! where the match is so the panels can highlight it.

pub mod appimage;
pub mod apt;
pub mod dnf;
pub mod flatpak;
pub mod kernel;
pub mod manager;
pub mod pacman;
pub mod rpm;
pub mod zypper;

use manager::{Manager, Package};

/// Everything the Software view shows. Each part is `None` when its tool isn't installed
/// (no known package manager, no flatpak), which the cards report as "not available".
#[derive(Debug, Clone, Default)]
pub struct Software {
    /// Native packages: repo and foreign, in name order.
    pub packages: Option<Vec<Package>>,
    /// Flatpak apps and runtimes.
    pub flatpaks: Option<flatpak::Flatpaks>,
    /// AppImages, in name order (never `None`: no AppImages is just an empty list).
    pub appimages: Vec<appimage::AppImage>,
    /// The package manager's log.
    pub history: Option<manager::History>,
    /// The running and installed kernels.
    pub kernel: kernel::Kernel,
}

/// Reads everything. Run it in a background task.
pub fn load() -> Software {
    let manager = Manager::current();
    let packages = manager.and_then(Manager::installed);
    Software {
        kernel: kernel::load(packages.as_deref()),
        packages,
        flatpaks: flatpak::installed(),
        appimages: appimage::find_all(),
        history: manager.and_then(Manager::history),
    }
}

/// Where `needle` first appears in `haystack`, ignoring case, as a byte range of
/// `haystack`. An empty needle matches nothing (callers treat "no search" separately).
pub fn find(haystack: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    // Compare one character at a time, each lowercased, so the range lines up with
    // `haystack`'s own bytes even where lowercasing changes a character's length.
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    for (start, _) in haystack.char_indices() {
        let mut rest = haystack[start..].char_indices();
        let mut end = start;
        let mut matched = true;
        for n in needle.chars() {
            match rest.next() {
                Some((offset, h)) if same(h, n) => end = start + offset + h.len_utf8(),
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if matched {
            return Some(start..end);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_ignores_case_and_reports_the_range() {
        assert_eq!(find("Firefox", "fox"), Some(4..7));
        assert_eq!(find("firefox", "FIRE"), Some(0..4));
        assert_eq!(find("gimp", "krita"), None);
        assert_eq!(find("gimp", ""), None);
        // Non-ASCII text: the range is in bytes of the original.
        assert_eq!(find("Ölbild Ärger", "är"), Some(8..11));
    }
}
