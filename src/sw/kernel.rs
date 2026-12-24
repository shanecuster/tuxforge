//! The kernel: running and installed versions, scheduler, build options and boot
//! parameters.
//!
//! Everything is readable without root: `/proc/version`, `/proc/cmdline`, `/proc/config.gz`
//! (or `/boot/config-*` where the distro ships that), `/sys/kernel/sched_ext` and the
//! folders in `/usr/lib/modules`.
//!
//! The kernel doesn't report the name of its default scheduler, so [`default_scheduler`]
//! works it out from the version and build options.

use std::path::Path;
use std::process::{Command, Stdio};

use chrono::{DateTime, NaiveDate};

use super::manager::Package;

/// Where kernels keep their modules, one folder per installed kernel.
const MODULES: &str = "/usr/lib/modules";

/// What only changes with an upgrade or a reboot. Read in the background.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kernel {
    /// The running release, e.g. "7.4.0-2-cachyos".
    pub running: Option<String>,
    /// The day the running kernel was built.
    pub built: Option<NaiveDate>,
    /// The running kernel's build options.
    pub options: Options,
    /// Installed kernels, in package (or release) order.
    pub installed: Vec<Installed>,
    /// The parameters the kernel was booted with.
    pub parameters: Vec<String>,
}

/// One installed kernel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// Its release: the name of its modules folder.
    pub release: String,
    /// The package that owns it, on distros that record it (`pkgbase`).
    pub package: Option<String>,
    /// The package's version, when known.
    pub version: Option<String>,
}

/// The build options the card shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// The compiler, e.g. "clang 23.1.7".
    pub compiler: Option<String>,
    /// How readily the kernel interrupts itself: "full", "lazy", "voluntary", "none" or
    /// "real-time". The built-in default; see [`preemption`] for the boot override.
    pub preemption: Option<&'static str>,
    /// Timer ticks per second.
    pub hz: Option<u32>,
    /// Whether scheduler programs (sched_ext) can be loaded.
    pub sched_ext: bool,
    /// Built with the BORE scheduler.
    pub bore: bool,
}

/// Reads everything, with package versions looked up in `packages`.
pub fn load(packages: Option<&[Package]>) -> Kernel {
    let running = crate::facts::kernel();
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    Kernel {
        built: parse_built(&read("/proc/version")),
        options: running
            .as_deref()
            .and_then(config)
            .map(|text| parse_config(&text))
            .unwrap_or_default(),
        installed: installed(Path::new(MODULES), packages.unwrap_or_default()),
        parameters: parse_parameters(&read("/proc/cmdline")),
        running,
    }
}

/// The running kernel's build configuration. `/proc/config.gz` is unpacked by `gzip`,
/// which every distro has, rather than by another dependency.
fn config(release: &str) -> Option<String> {
    let unpacked = Command::new("gzip")
        .args(["-dc", "/proc/config.gz"])
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    unpacked.or_else(|| std::fs::read_to_string(format!("/boot/config-{release}")).ok())
}

/// Picks the shown options out of a kernel config ("CONFIG_HZ=1000" lines).
fn parse_config(text: &str) -> Options {
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim_matches('"'))
    };
    let on = |key: &str| value(key) == Some("y");
    Options {
        // "clang version 23.1.7" reads better without the middle word.
        compiler: value("CONFIG_CC_VERSION_TEXT").map(|v| v.replacen(" version ", " ", 1)),
        preemption: [
            ("CONFIG_PREEMPT_RT", "real-time"),
            ("CONFIG_PREEMPT_LAZY", "lazy"),
            ("CONFIG_PREEMPT", "full"),
            ("CONFIG_PREEMPT_VOLUNTARY", "voluntary"),
            ("CONFIG_PREEMPT_NONE", "none"),
        ]
        .into_iter()
        .find(|(key, _)| on(key))
        .map(|(_, name)| name),
        hz: value("CONFIG_HZ").and_then(|v| v.parse().ok()),
        sched_ext: on("CONFIG_SCHED_CLASS_EXT"),
        bore: on("CONFIG_SCHED_BORE"),
    }
}

/// The build date at the end of `/proc/version`, in either form kernels use:
/// "Wed, 23 Dec 2026 16:59:22 +0000" or "Wed Dec 23 16:59:22 UTC 2026".
fn parse_built(version: &str) -> Option<NaiveDate> {
    let words: Vec<&str> = version.split_whitespace().collect();
    let last = words.get(words.len().checked_sub(6)?..)?;
    if let Ok(t) = DateTime::parse_from_rfc2822(&last.join(" ")) {
        return Some(t.with_timezone(&chrono::Local).date_naive());
    }
    let date = format!("{} {} {}", last[1], last[2], last[5]);
    NaiveDate::parse_from_str(&date, "%b %d %Y").ok()
}

/// The kernels with a modules folder under `root`. Folders without a `kernel` folder are
/// leftovers (out-of-tree modules of a removed kernel) and are skipped.
fn installed(root: &Path, packages: &[Package]) -> Vec<Installed> {
    let Ok(folders) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut list: Vec<Installed> = folders
        .flatten()
        .filter(|f| f.path().join("kernel").is_dir())
        .map(|f| {
            let package = std::fs::read_to_string(f.path().join("pkgbase"))
                .ok()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty());
            let version = packages
                .iter()
                .find(|p| Some(&p.name) == package.as_ref())
                .map(|p| p.version.clone());
            Installed {
                release: f.file_name().to_string_lossy().into_owned(),
                package,
                version,
            }
        })
        .collect();
    list.sort_by(|a, b| (&a.package, &a.release).cmp(&(&b.package, &b.release)));
    list
}

/// Splits a kernel command line at spaces, except inside double quotes.
fn parse_parameters(text: &str) -> Vec<String> {
    let mut quoted = false;
    text.trim()
        .split(|c: char| {
            quoted ^= c == '"';
            c.is_whitespace() && !quoted
        })
        .filter(|p| !p.is_empty())
        .map(String::from)
        .collect()
}

/// The preemption mode in use as far as can be told without root: a `preempt=` boot
/// parameter if there is one, else the built-in default.
pub fn preemption(kernel: &Kernel) -> Option<&str> {
    kernel
        .parameters
        .iter()
        .rev()
        .find_map(|p| p.strip_prefix("preempt="))
        .or(kernel.options.preemption)
}

/// The kernel's own scheduler: BORE when built with it, else EEVDF from 6.6 on and CFS
/// before that.
pub fn default_scheduler(kernel: &Kernel) -> Option<&'static str> {
    if kernel.options.bore {
        return Some("BORE");
    }
    let mut numbers = kernel
        .running
        .as_deref()?
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| n.parse::<u32>().ok());
    let version = (numbers.next()??, numbers.next()??);
    Some(if version >= (6, 6) { "EEVDF" } else { "CFS" })
}

/// The loaded sched_ext scheduler, e.g. "cosmos_1.0". `None` when the kernel's own
/// scheduler is in charge. Two tiny `/sys` reads, so it's fine to call on every tick.
pub fn sched_ext() -> Option<String> {
    let read = |path: &str| std::fs::read_to_string(path).ok();
    if read("/sys/kernel/sched_ext/state")?.trim() == "disabled" {
        return None;
    }
    let name = read("/sys/kernel/sched_ext/root/ops").unwrap_or_default();
    Some(match name.trim() {
        "" => "unnamed".to_string(),
        name => name.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_options() {
        let o = parse_config(
            "CONFIG_CC_VERSION_TEXT=\"clang version 23.1.7\"\nCONFIG_PREEMPT_BUILD=y\n\
             CONFIG_PREEMPT=y\n# CONFIG_PREEMPT_LAZY is not set\nCONFIG_HZ_1000=y\n\
             CONFIG_HZ=1000\nCONFIG_SCHED_CLASS_EXT=y\n",
        );
        assert_eq!(o.compiler.as_deref(), Some("clang 23.1.7"));
        assert_eq!(o.preemption, Some("full"));
        assert_eq!(o.hz, Some(1000));
        assert!(o.sched_ext && !o.bore);
        assert_eq!(parse_config(""), Options::default());
    }

    #[test]
    fn build_dates_in_both_forms() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 23);
        for end in [
            "Wed, 23 Dec 2026 12:00:00 +0000",
            "Wed Dec 23 12:00:00 UTC 2026",
        ] {
            let text = format!("Linux version 7.4.0 (a@b) (gcc) #1 SMP {end}\n");
            assert_eq!(parse_built(&text), day, "{end}");
        }
        assert_eq!(parse_built("Linux"), None);
        assert_eq!(parse_built("Linux version 7.4.0 with no date at all"), None);
    }

    #[test]
    fn installed_kernels_skip_leftover_folders() {
        let root = std::env::temp_dir().join(format!("tuxforge-kernels-{}", std::process::id()));
        for folder in ["7.4.0-2-x/kernel", "6.18.69-1-lts/kernel", "7.3.0-1-x/dkms"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        std::fs::write(root.join("7.4.0-2-x/pkgbase"), "linux-x\n").unwrap();
        let packages = [Package {
            name: "linux-x".into(),
            version: "7.4.0-2".into(),
            description: String::new(),
            size: 0,
            explicit: true,
            repo: None,
        }];
        let list = installed(&root, &packages);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(list.len(), 2);
        // No pkgbase file: only the release is known.
        assert_eq!(list[0].release, "6.18.69-1-lts");
        assert_eq!(list[0].package, None);
        assert_eq!(list[1].package.as_deref(), Some("linux-x"));
        assert_eq!(list[1].version.as_deref(), Some("7.4.0-2"));
    }

    #[test]
    fn parameters_keep_quoted_spaces() {
        assert_eq!(
            parse_parameters("quiet  dyndbg=\"file a.c +p\" rw\n"),
            ["quiet", "dyndbg=\"file a.c +p\"", "rw"]
        );
    }

    #[test]
    fn scheduler_and_preemption() {
        let mut k = Kernel {
            running: Some("7.4.0-2-cachyos".into()),
            ..Kernel::default()
        };
        assert_eq!(default_scheduler(&k), Some("EEVDF"));
        k.running = Some("6.5.13".into());
        assert_eq!(default_scheduler(&k), Some("CFS"));
        k.options.bore = true;
        assert_eq!(default_scheduler(&k), Some("BORE"));
        k.options.preemption = Some("full");
        assert_eq!(preemption(&k), Some("full"));
        k.parameters = vec!["preempt=lazy".into()];
        assert_eq!(preemption(&k), Some("lazy"));
    }
}
