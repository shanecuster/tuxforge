//! Mounted filesystems, and their free space without ever freezing the screen.
//!
//! **The list** comes from `/proc/self/mounts`, a file the kernel generates. Reading it
//! never touches the mounts themselves, so it is safe even when a network share is dead.
//! Whether a drive is removable is read from `/sys`, which is equally safe.
//!
//! **Free space** needs `statvfs` on the mount point, and that is the call that can hang:
//! on an NFS share mounted `hard` whose server is gone, or a stuck FUSE mount like rclone,
//! it may never return. So every space check runs in a background [`Task`], one per mount
//! point, and the screen only looks at the last answer:
//! - a check still going after [`TIMEOUT`] is shown as "not responding";
//! - a hung check leaves one parked thread for that mount and no new check is started for
//!   it until it returns, so a dead share can't pile up threads either.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use crate::background::Task;

/// How long a space check may take before the mount is shown as not responding.
pub const TIMEOUT: Duration = Duration::from_secs(2);

/// What kind of storage a mount is, which decides where it's shown and how it's labelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An internal disk.
    Local,
    /// A USB stick, SD card or other drive the kernel marks removable.
    Removable,
    /// A network share or user-space mount: NFS, SMB, sshfs, rclone and other `fuse.*`.
    Network,
}

/// One mounted filesystem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// What is mounted: "/dev/nvme0n1p2", "server:/export", "GoogleDrive:".
    pub source: String,
    /// Where: "/", "/mnt/backup-drive".
    pub point: String,
    /// The filesystem type: "btrfs", "ext4", "fuse.rclone".
    pub fs: String,
    /// Local, removable or network.
    pub kind: Kind,
}

/// Filesystem types that are kernel plumbing, not storage. They are never listed.
const PSEUDO: [&str; 26] = [
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "tmpfs",
    "ramfs",
    "cgroup",
    "cgroup2",
    "pstore",
    "bpf",
    "securityfs",
    "debugfs",
    "tracefs",
    "configfs",
    "fusectl",
    "efivarfs",
    "mqueue",
    "hugetlbfs",
    "autofs",
    "binfmt_misc",
    "rpc_pipefs",
    "nsfs",
    "squashfs",
    "overlay",
    "selinuxfs",
    "fuse.portal",
];

/// Whether a filesystem type is a network or user-space mount. Their free space isn't a
/// local disk's, and asking for it is what can stall. (`fuseblk`, used for local NTFS and
/// exFAT drives, is a real disk and doesn't count.)
pub fn is_network_fs(fs: &str) -> bool {
    const NETWORK: [&str; 10] = [
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "smbfs",
        "sshfs",
        "9p",
        "davfs",
        "ceph",
        "glusterfs",
    ];
    fs.starts_with("fuse.") || NETWORK.contains(&fs)
}

/// Every storage mount on the system, in `/proc/self/mounts` order.
pub fn read() -> Vec<Mount> {
    match std::fs::read_to_string("/proc/self/mounts") {
        Ok(text) => parse(&text, is_removable_device),
        Err(_) => Vec::new(),
    }
}

/// Parses `/proc/self/mounts` text ("source point fstype options 0 0" per line), dropping
/// kernel plumbing. `removable` says whether a source device is a removable drive.
pub fn parse(text: &str, removable: impl Fn(&str) -> bool) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (source, point, fs) = (fields.next()?, fields.next()?, fields.next()?);
            if PSEUDO.contains(&fs) || point.starts_with("/proc") || point.starts_with("/sys") {
                return None;
            }
            let kind = if is_network_fs(fs) {
                Kind::Network
            } else if removable(source) {
                Kind::Removable
            } else {
                Kind::Local
            };
            Some(Mount {
                source: unescape(source),
                point: unescape(point),
                fs: fs.to_string(),
                kind,
            })
        })
        .collect()
}

/// Undoes the octal escapes the kernel uses in mount paths: `\040` is a space, `\011` a
/// tab, `\012` a newline and `\134` a backslash.
fn unescape(field: &str) -> String {
    field
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

/// Whether the block device `source` (e.g. "/dev/sda1") is on a removable drive: the
/// kernel's `removable` flag on the whole disk, or a disk attached over USB. Only `/sys` and
/// `/dev` symlinks are read, never the mount.
pub fn is_removable_device(source: &str) -> bool {
    if !source.starts_with("/dev/") {
        return false;
    }
    // Resolve /dev/disk/by-... and /dev/mapper links to the real node, e.g. "sda1".
    let Ok(node) = std::fs::canonicalize(source) else {
        return false;
    };
    let Some(name) = node.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Ok(mut dir) = std::fs::canonicalize(Path::new("/sys/class/block").join(name)) else {
        return false;
    };
    // A partition's sysfs folder sits inside its disk's; the flag lives on the disk.
    if dir.join("partition").exists() {
        dir.pop();
    }
    let flag = std::fs::read_to_string(dir.join("removable")).unwrap_or_default();
    flag.trim() == "1" || dir.to_string_lossy().contains("/usb")
}

/// Mount points under these are system plumbing (EFI, runtime, snaps, containers), not
/// places you keep files.
const SYSTEM_POINTS: [&str; 5] = ["/boot", "/efi", "/run", "/snap", "/var/lib"];

/// Whether a mount point is system plumbing ([`SYSTEM_POINTS`]). Removable drives under
/// `/run/media` are not, since that's where desktops mount USB sticks.
pub fn is_system_point(point: &str) -> bool {
    if point.starts_with("/run/media/") {
        return false;
    }
    SYSTEM_POINTS
        .iter()
        .any(|s| point == *s || point.starts_with(&format!("{s}/")))
}

/// The same filesystem mounted at several points (btrfs subvolumes for `/`, `/home`,
/// `/var/log`...) has the same free space everywhere, so only its shortest mount point is
/// kept. Returns each kept mount with the other points that share its source. `/` sorts
/// first, then shorter paths, then alphabetically.
pub fn dedupe(mounts: &[Mount]) -> Vec<(Mount, Vec<String>)> {
    let mut sorted: Vec<&Mount> = mounts.iter().collect();
    sorted.sort_by(|a, b| (a.point.len(), &a.point).cmp(&(b.point.len(), &b.point)));
    let mut kept: Vec<(Mount, Vec<String>)> = Vec::new();
    for m in sorted {
        match kept.iter_mut().find(|(k, _)| k.source == m.source) {
            Some((_, others)) => others.push(m.point.clone()),
            None => kept.push((m.clone(), Vec::new())),
        }
    }
    kept
}

/// A mount point for display: your home folder shortened to "~", and desktop-mounted USB
/// drives (`/run/media/<user>/<label>`) to `/run/media/…/<label>`, which keeps the label
/// visible and your user name off the screen.
pub fn display_point(point: &str) -> String {
    if let Some(rest) = point.strip_prefix("/run/media/")
        && let Some((_user, label)) = rest.split_once('/')
    {
        return format!("/run/media/…/{label}");
    }
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && home != "/" => {
            if point == home {
                "~".into()
            } else if let Some(rest) = point.strip_prefix(&format!("{home}/")) {
                format!("~/{rest}")
            } else {
                point.into()
            }
        }
        _ => point.into(),
    }
}

/// Size and free space of one filesystem, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// The filesystem's size.
    pub total: u64,
    /// Space an ordinary user can still write (excludes blocks reserved for root).
    pub available: u64,
}

impl Space {
    /// Bytes in use.
    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.available)
    }

    /// How full it is, from 0.0 to 1.0 (0 for an empty-sized filesystem).
    pub fn ratio(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.used() as f64 / self.total as f64
        }
    }
}

/// What the screen knows about one mount's space right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceState {
    /// The first check hasn't answered yet (and isn't late).
    Checking,
    /// The last answer.
    Ready(Space),
    /// A check has been running longer than [`TIMEOUT`].
    NotResponding,
    /// The check returned an error (permission denied, unmounted meanwhile...).
    Failed,
}

/// The background space checks, one task per mount point, shared by every panel.
pub struct SpaceProbe {
    /// Mount point -> its task. Each task's result is `None` when statvfs failed.
    tasks: Mutex<HashMap<String, Task<Option<Space>>>>,
    /// How long a check may run before the mount counts as not responding ([`TIMEOUT`];
    /// tests use a shorter one).
    timeout: Duration,
    /// The check itself: [`statvfs`] (tests swap in one that hangs).
    check: fn(&str) -> Option<Space>,
}

/// The one shared probe, so the Overview and Hardware views never check the same mount
/// twice at once.
static PROBE: LazyLock<SpaceProbe> = LazyLock::new(|| SpaceProbe::new(TIMEOUT, statvfs));

/// The shared space probe.
pub fn probe() -> &'static SpaceProbe {
    &PROBE
}

impl SpaceProbe {
    /// A probe that runs `check` on each mount point and gives up waiting after `timeout`.
    fn new(timeout: Duration, check: fn(&str) -> Option<Space>) -> SpaceProbe {
        SpaceProbe {
            tasks: Mutex::new(HashMap::new()),
            timeout,
            check,
        }
    }

    /// The task for `point`, created on first use.
    fn task(&self, point: &str) -> Task<Option<Space>> {
        let mut tasks = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        tasks.entry(point.to_string()).or_default().clone()
    }

    /// Starts a fresh check of `point` if its last answer is older than `max_age` and no
    /// check is running. Never waits.
    pub fn request(&self, point: &str, max_age: Duration) {
        let task = self.task(point);
        if task.age().is_some_and(|age| age < max_age) {
            return;
        }
        let path = point.to_string();
        let check = self.check;
        task.start(move || check(&path));
    }

    /// Waits up to `limit` (in total) for the checks of `points` to answer. Used after a
    /// refresh so local disks show at once; anything slower simply isn't ready yet.
    pub fn wait_briefly(&self, points: &[&str], limit: Duration) {
        let end = std::time::Instant::now() + limit;
        for point in points {
            let left = end.saturating_duration_since(std::time::Instant::now());
            self.task(point).wait_briefly(left);
        }
    }

    /// What is known about `point` now.
    pub fn state(&self, point: &str) -> SpaceState {
        let task = self.task(point);
        if task.running_for().is_some_and(|t| t > self.timeout) {
            return SpaceState::NotResponding;
        }
        match task.value() {
            Some(Some(space)) => SpaceState::Ready(space),
            Some(None) => SpaceState::Failed,
            None => SpaceState::Checking,
        }
    }
}

/// Size and free space of the filesystem at `path`, via the C library's `statvfs`. This is
/// the call that can block, so it only ever runs inside a background task.
fn statvfs(path: &str) -> Option<Space> {
    let c_path = std::ffi::CString::new(path).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a valid NUL-terminated string and `stat` points to writable memory
    // big enough for a `statvfs` struct; the call fills it in when it returns 0.
    let stat = unsafe {
        if libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return None;
        }
        stat.assume_init()
    };
    // Sizes are counted in fragments of `f_frsize` bytes. The casts widen to u64 on every
    // platform (the field types differ between 32- and 64-bit systems).
    let unit = stat.f_frsize as u64;
    Some(Space {
        total: stat.f_blocks as u64 * unit,
        available: stat.f_bavail as u64 * unit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
/dev/nvme0n1p2 / btrfs rw,noatime,subvol=/@ 0 0
proc /proc proc rw 0 0
tmpfs /tmp tmpfs rw 0 0
/dev/nvme0n1p2 /home btrfs rw,subvol=/@home 0 0
/dev/nvme0n1p1 /boot vfat rw 0 0
/dev/nvme1n1p1 /mnt/backup\\040drive ext4 rw 0 0
/dev/sda1 /run/media/me/CIRCUITPY vfat rw 0 0
GoogleDrive: /home/me/GoogleDrive fuse.rclone rw 0 0
nas:/export /mnt/nas nfs4 rw,hard 0 0
";

    /// Parses SAMPLE with only /dev/sda1 removable.
    fn sample() -> Vec<Mount> {
        parse(SAMPLE, |dev| dev == "/dev/sda1")
    }

    #[test]
    fn plumbing_is_dropped_and_kinds_are_set() {
        let m = sample();
        let points: Vec<&str> = m.iter().map(|m| m.point.as_str()).collect();
        assert!(!points.contains(&"/proc") && !points.contains(&"/tmp"));
        let kind = |p: &str| m.iter().find(|m| m.point == p).unwrap().kind;
        assert_eq!(kind("/"), Kind::Local);
        assert_eq!(kind("/run/media/me/CIRCUITPY"), Kind::Removable);
        assert_eq!(kind("/home/me/GoogleDrive"), Kind::Network);
        assert_eq!(kind("/mnt/nas"), Kind::Network);
    }

    #[test]
    fn escaped_spaces_are_restored() {
        assert!(sample().iter().any(|m| m.point == "/mnt/backup drive"));
    }

    #[test]
    fn network_types() {
        for fs in ["fuse.rclone", "fuse.sshfs", "nfs4", "cifs"] {
            assert!(is_network_fs(fs), "{fs}");
        }
        for fs in ["btrfs", "ext4", "fuseblk", "vfat"] {
            assert!(!is_network_fs(fs), "{fs}");
        }
    }

    #[test]
    fn system_points() {
        assert!(is_system_point("/boot"));
        assert!(is_system_point("/boot/efi"));
        assert!(!is_system_point("/bootleg"));
        assert!(!is_system_point("/run/media/me/USB"));
        assert!(is_system_point("/run/user/1000/doc"));
    }

    #[test]
    fn subvolumes_collapse_onto_the_shortest_point() {
        let kept = dedupe(&sample());
        assert_eq!(kept[0].0.point, "/");
        assert_eq!(kept[0].1, ["/home"]);
        assert_eq!(
            kept.iter()
                .filter(|(m, _)| m.source == "/dev/nvme0n1p2")
                .count(),
            1
        );
    }

    #[test]
    fn space_maths() {
        let s = Space {
            total: 200,
            available: 50,
        };
        assert_eq!(s.used(), 150);
        assert_eq!(s.ratio(), 0.75);
        assert_eq!(
            Space {
                total: 0,
                available: 0
            }
            .ratio(),
            0.0
        );
    }

    #[test]
    fn a_hung_mount_shows_not_responding_without_blocking() {
        // A check that never comes back in time, like statvfs on a dead NFS share.
        fn hangs(_: &str) -> Option<Space> {
            std::thread::sleep(Duration::from_secs(2));
            None
        }
        let probe = SpaceProbe::new(Duration::from_millis(50), hangs);
        let started = std::time::Instant::now();
        probe.request("/mnt/dead", Duration::ZERO);
        // `request` returned at once, and the mount reads "checking" until the timeout...
        assert!(started.elapsed() < Duration::from_millis(40));
        assert_eq!(probe.state("/mnt/dead"), SpaceState::Checking);
        std::thread::sleep(Duration::from_millis(80));
        // ...then "not responding", and asking again doesn't start a second hung thread.
        assert_eq!(probe.state("/mnt/dead"), SpaceState::NotResponding);
        probe.request("/mnt/dead", Duration::ZERO);
        assert!(probe.task("/mnt/dead").running_for().unwrap() > Duration::from_millis(50));
    }

    #[test]
    fn desktop_usb_mounts_hide_the_user_name() {
        assert_eq!(
            display_point("/run/media/someone/CIRCUITPY"),
            "/run/media/…/CIRCUITPY"
        );
        assert_eq!(display_point("/mnt/data"), "/mnt/data");
    }

    #[test]
    fn the_root_filesystem_can_be_probed() {
        let probe = probe();
        probe.request("/", Duration::ZERO);
        probe.wait_briefly(&["/"], Duration::from_secs(5));
        match probe.state("/") {
            SpaceState::Ready(space) => assert!(space.total > 0),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_missing_path_fails_cleanly() {
        let p = "/definitely/not/a/mount/tuxforge";
        probe().request(p, Duration::ZERO);
        probe().wait_briefly(&[p], Duration::from_secs(5));
        assert_eq!(probe().state(p), SpaceState::Failed);
    }
}
