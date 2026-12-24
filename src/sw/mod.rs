//! Readers for the Software view: the kernel, installed packages, Flatpaks and AppImages.
//!
//! - [`pacman`]: repo and foreign (AUR or locally built) packages, read straight from
//!   pacman's local database, with each package's repo from `pacman -Sl`; and every
//!   installation in pacman's log, for the install history.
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
pub mod flatpak;
pub mod kernel;
pub mod pacman;

/// Everything the Software view shows. Each part is `None` when its tool isn't installed
/// (no pacman on a Debian system, no flatpak), which the cards report as "not available".
#[derive(Debug, Clone, Default)]
pub struct Software {
    /// Native packages: repo and foreign, in name order.
    pub packages: Option<Vec<pacman::Package>>,
    /// Flatpak apps and runtimes.
    pub flatpaks: Option<flatpak::Flatpaks>,
    /// AppImages, in name order (never `None`: no AppImages is just an empty list).
    pub appimages: Vec<appimage::AppImage>,
    /// Package installations from pacman's log, oldest first.
    pub installs: Option<Vec<pacman::Install>>,
    /// The running and installed kernels.
    pub kernel: kernel::Kernel,
}

/// Reads everything. Run it in a background task.
pub fn load() -> Software {
    let packages = pacman::installed();
    Software {
        kernel: kernel::load(packages.as_deref()),
        packages,
        flatpaks: flatpak::installed(),
        appimages: appimage::find_all(),
        installs: pacman::installs(),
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
