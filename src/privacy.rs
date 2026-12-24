//! Screenshot mode: hiding private details before they reach the screen.
//!
//! Panels never decide for themselves whether to show an IP address, MAC address, serial
//! number, disk UUID or hostname. They pass the value and its [`Private`] kind through
//! [`shown`] (or a boot parameter through [`boot_parameter`]), which swaps it for a
//! placeholder while screenshot mode (`x`) is on. Keeping the rule in one place means a new
//! panel can't forget it.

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
    /// A disk or partition UUID.
    Uuid,
}

impl Private {
    /// The text shown in place of a hidden value.
    pub fn placeholder(self) -> &'static str {
        match self {
            Private::Hostname => "hidden-host",
            Private::Ip => "•••.•••.•••.•••",
            Private::Mac => "••:••:••:••:••:••",
            Private::Serial | Private::Uuid => "••••••••",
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

/// A kernel boot parameter as it should appear on screen. In screenshot mode, the disk IDs
/// in it are swapped for a placeholder and the rest is kept, so "root=UUID=29003a3e-..."
/// still reads as "root=UUID=••••••••". Hidden are:
/// - full UUIDs anywhere ("rd.luks.name=<uuid>=root", "/dev/mapper/luks-<uuid>");
/// - whatever follows "UUID=" (FAT and MBR IDs are shorter than a full UUID);
/// - names under "/dev/disk/by-...", which hold serial numbers and UUIDs.
pub fn boot_parameter(parameter: &str, screenshot: bool) -> Cow<'_, str> {
    if !screenshot {
        return Cow::Borrowed(parameter);
    }
    let mut out = String::new();
    let mut rest = parameter;
    while let Some(c) = rest.chars().next() {
        // How many bytes from here are an ID. All the characters counted are ASCII.
        let hidden = if is_uuid(rest) {
            UUID_LENGTH
        } else if ends_with_ignoring_case(&out, "uuid=") {
            run(rest, |c| c.is_ascii_hexdigit() || c == '-')
        } else if out
            .rsplit_once("/dev/disk/by-")
            .is_some_and(|(_, kind)| kind.ends_with('/') && kind.len() > 1)
        {
            run(rest, |c| !matches!(c, ':' | ',' | '"') && c.is_ascii())
        } else {
            0
        };
        if hidden > 0 {
            out.push_str(Private::Uuid.placeholder());
            rest = &rest[hidden..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    Cow::Owned(out)
}

/// The length of a full UUID: 32 hex digits and 4 dashes.
const UUID_LENGTH: usize = 36;

/// Whether `text` starts with a full UUID (8-4-4-4-12 hex digits).
fn is_uuid(text: &str) -> bool {
    text.len() >= UUID_LENGTH
        && text.bytes().take(UUID_LENGTH).enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

/// Whether `text` ends with the ASCII `suffix`, in any case.
fn ends_with_ignoring_case(text: &str, suffix: &str) -> bool {
    text.len()
        .checked_sub(suffix.len())
        .and_then(|at| text.get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(suffix))
}

/// How many bytes at the start of `text` are characters that `wanted` accepts.
fn run(text: &str, wanted: impl Fn(char) -> bool) -> usize {
    text.find(|c| !wanted(c)).unwrap_or(text.len())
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
    fn boot_parameters_lose_only_their_disk_ids() {
        let id = "29003a3e-9f35-4c16-93e6-7c8df182a648";
        for (parameter, hidden) in [
            (format!("root=UUID={id}"), "root=UUID=••••••••"),
            (
                format!("rd.luks.name={id}=root"),
                "rd.luks.name=••••••••=root",
            ),
            (
                format!("resume=/dev/mapper/luks-{id}"),
                "resume=/dev/mapper/luks-••••••••",
            ),
            ("root=PARTUUID=1a2b3c4d-02".into(), "root=PARTUUID=••••••••"),
            (
                "cryptdevice=/dev/disk/by-id/nvme-Disk_S3R1AL:root".into(),
                "cryptdevice=/dev/disk/by-id/••••••••:root",
            ),
            ("rootflags=subvol=/@".into(), "rootflags=subvol=/@"),
            ("quiet".into(), "quiet"),
        ] {
            assert_eq!(boot_parameter(&parameter, true), hidden);
            assert_eq!(boot_parameter(&parameter, false), parameter);
        }
    }

    #[test]
    fn screenshot_mode_hides_every_kind() {
        for kind in [
            Private::Hostname,
            Private::Ip,
            Private::Mac,
            Private::Serial,
            Private::Uuid,
        ] {
            let out = shown("secret-value", kind, true);
            assert!(!out.contains("secret"), "{kind:?}");
            assert_eq!(out, kind.placeholder());
        }
    }
}
