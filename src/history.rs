//! Recent history for the graphs: CPU, RAM, GPU, network, disk activity and CPU
//! temperature, one sample a second for the last ten minutes.
//!
//! One [`History`] is shared by every graph card (through [`Shared`]) and sampled by the
//! app once a tick, whichever view is on screen, so the graphs are already filled in when
//! you switch to them. A sample reads a handful of small files in `/proc` and `/sys`
//! (`/proc/stat`, `/proc/meminfo`, `/proc/net/dev`, `/proc/diskstats`, one temperature and
//! one GPU load file), which costs microseconds. A GPU that is runtime-suspended is not
//! read, so sampling never wakes it.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::hw::{self, gpu, sensors};

/// How many samples each series keeps (ten minutes at one a second).
pub const CAPACITY: usize = 600;

/// The device lists (disks, network interfaces, GPU, temperature file) are re-found this
/// often, so a plugged-in drive or new interface joins the graphs.
const RESCAN_EVERY: Duration = Duration::from_secs(30);

/// The history, shared between the app (which samples it) and the graph cards (which draw
/// it). Everything runs on the UI thread, so `Rc<RefCell>` is enough.
pub type Shared = Rc<RefCell<History>>;

/// One series of samples, oldest first. A `None` sample means "not available then".
#[derive(Debug, Clone, Default)]
pub struct Series {
    /// The samples, at most [`CAPACITY`].
    values: VecDeque<Option<f64>>,
}

impl Series {
    /// Adds a sample, dropping the oldest when full.
    pub fn push(&mut self, value: Option<f64>) {
        if self.values.len() == CAPACITY {
            self.values.pop_front();
        }
        self.values.push_back(value);
    }

    /// The last `count` samples (fewer if there aren't that many yet), oldest first.
    pub fn last(&self, count: usize) -> Vec<Option<f64>> {
        let skip = self.values.len().saturating_sub(count);
        self.values.iter().skip(skip).copied().collect()
    }

    /// The newest sample that has a value.
    pub fn latest(&self) -> Option<f64> {
        self.values.iter().rev().find_map(|v| *v)
    }

    /// The highest value in the last `count` samples.
    pub fn peak(&self, count: usize) -> Option<f64> {
        self.last(count).into_iter().flatten().reduce(f64::max)
    }
}

/// Every series the graphs draw, plus what's needed to turn counters into rates.
#[derive(Debug, Default)]
pub struct History {
    /// CPU load, 0.0 to 1.0.
    pub cpu: Series,
    /// RAM in use, 0.0 to 1.0.
    pub ram: Series,
    /// The main GPU's load, 0.0 to 1.0.
    pub gpu: Series,
    /// Bytes per second received, all physical interfaces together.
    pub net_down: Series,
    /// Bytes per second sent.
    pub net_up: Series,
    /// Bytes per second read from all disks.
    pub disk_read: Series,
    /// Bytes per second written.
    pub disk_write: Series,
    /// CPU temperature in °C.
    pub cpu_temp: Series,

    /// The last CPU counters: (busy, total) jiffies.
    cpu_last: Option<(u64, u64)>,
    /// The last network counters (down, up) and disk counters (read, written), and when.
    counters_last: Option<Counters>,
    /// The devices to read, found at most every [`RESCAN_EVERY`].
    devices: Option<(Devices, Instant)>,
}

/// Byte counters at one moment: network (down, up), disks (read, written), and when.
type Counters = ((u64, u64), (u64, u64), Instant);

/// What the sampler reads, found once and re-found now and then.
#[derive(Debug, Default)]
struct Devices {
    /// Whole disks by kernel name ("nvme0n1"), from /sys/block.
    disks: Vec<String>,
    /// Physical network interfaces (not loopback, bridges or tunnels).
    interfaces: Vec<String>,
    /// The CPU temperature input file.
    cpu_temp: Option<PathBuf>,
    /// The main GPU (the boot display), if its driver reports a load.
    gpu: Option<gpu::Gpu>,
}

impl Devices {
    /// Finds the devices now.
    fn find() -> Devices {
        let interfaces = hw::list_dir("/sys/class/net")
            .into_iter()
            .filter(|n| {
                // Virtual interfaces (bridges, tunnels, containers) would count traffic twice.
                std::fs::canonicalize(format!("/sys/class/net/{n}"))
                    .is_ok_and(|p| !p.starts_with("/sys/devices/virtual"))
            })
            .collect();
        Devices {
            disks: hw::drives::list().into_iter().map(|d| d.name).collect(),
            interfaces,
            cpu_temp: sensors::cpu_temp_input(),
            gpu: gpu::list()
                .into_iter()
                .find(|g| g.driver.as_deref() == Some("amdgpu")),
        }
    }
}

impl History {
    /// An empty history, shared.
    pub fn shared() -> Shared {
        Rc::new(RefCell::new(History::default()))
    }

    /// Takes one sample of everything. The first call only sets the counters, so rates
    /// start with the second.
    pub fn sample(&mut self) {
        if self
            .devices
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= RESCAN_EVERY)
        {
            self.devices = Some((Devices::find(), Instant::now()));
        }
        let Some((devices, _)) = &self.devices else {
            return;
        };

        // CPU: the change in busy time over the change in total time.
        let cpu = cpu_jiffies();
        let load = match (self.cpu_last, cpu) {
            (Some((b0, t0)), Some((b1, t1))) if t1 > t0 => {
                Some(b1.saturating_sub(b0) as f64 / (t1 - t0) as f64)
            }
            _ => None,
        };
        self.cpu_last = cpu.or(self.cpu_last);

        let ram = hw::memory::usage()
            .filter(|u| u.total > 0)
            .map(|u| u.total.saturating_sub(u.available) as f64 / u.total as f64);

        let gpu = devices.gpu.as_ref().and_then(|g| {
            // A sleeping GPU is idle by definition; reading it would wake it.
            if hw::is_suspended(&g.device) {
                Some(0.0)
            } else {
                hw::read_u64(g.device.join("gpu_busy_percent")).map(|p| p as f64 / 100.0)
            }
        });

        let temp = devices
            .cpu_temp
            .as_ref()
            .and_then(hw::read_i64)
            .map(|m| m as f64 / 1000.0);

        // Network and disks: the change in byte counters since the last sample.
        let net = network_bytes(&devices.interfaces);
        let disk = disk_bytes(&devices.disks);
        let now = Instant::now();
        let rates = self.counters_last.map(|(n0, d0, at)| {
            let secs = now.duration_since(at).as_secs_f64();
            let rate = |a: u64, b: u64| (secs > 0.0).then(|| b.saturating_sub(a) as f64 / secs);
            (
                rate(n0.0, net.0),
                rate(n0.1, net.1),
                rate(d0.0, disk.0),
                rate(d0.1, disk.1),
            )
        });
        self.counters_last = Some((net, disk, now));
        let (down, up, read, write) = rates.unwrap_or_default();

        self.cpu.push(load.map(|l| l.clamp(0.0, 1.0)));
        self.ram.push(ram);
        self.gpu.push(gpu);
        self.cpu_temp.push(temp);
        // No sample yet for the rates: skip rather than plot a fake zero.
        if rates.is_some() {
            self.net_down.push(down);
            self.net_up.push(up);
            self.disk_read.push(read);
            self.disk_write.push(write);
        }
    }

    /// Whether this machine has a GPU whose load can be read.
    pub fn has_gpu(&self) -> bool {
        self.devices.as_ref().is_some_and(|(d, _)| d.gpu.is_some())
    }
}

/// CPU (busy, total) jiffies from the first line of `/proc/stat`.
fn cpu_jiffies() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    parse_cpu_line(text.lines().next()?)
}

/// Parses "cpu  user nice system idle iowait irq softirq steal ...". Idle and iowait are
/// idle time; the rest (up to steal) is busy.
fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let fields: Vec<u64> = line
        .strip_prefix("cpu ")?
        .split_whitespace()
        .take(8)
        .filter_map(|f| f.parse().ok())
        .collect();
    if fields.len() < 5 {
        return None;
    }
    let total: u64 = fields.iter().sum();
    let idle = fields[3] + fields[4];
    Some((total - idle, total))
}

/// Total bytes (received, sent) on `interfaces`, from `/proc/net/dev`.
fn network_bytes(interfaces: &[String]) -> (u64, u64) {
    std::fs::read_to_string("/proc/net/dev")
        .map(|text| parse_net_dev(&text, interfaces))
        .unwrap_or_default()
}

/// Sums the receive and transmit byte columns of `/proc/net/dev` for `interfaces`.
fn parse_net_dev(text: &str, interfaces: &[String]) -> (u64, u64) {
    let mut total = (0, 0);
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        if !interfaces.iter().any(|i| i == name.trim()) {
            continue;
        }
        let fields: Vec<u64> = rest
            .split_whitespace()
            .filter_map(|f| f.parse().ok())
            .collect();
        // Receive bytes is the first column, transmit bytes the ninth.
        if fields.len() > 8 {
            total.0 += fields[0];
            total.1 += fields[8];
        }
    }
    total
}

/// Total bytes (read, written) on `disks`, from `/proc/diskstats`.
fn disk_bytes(disks: &[String]) -> (u64, u64) {
    std::fs::read_to_string("/proc/diskstats")
        .map(|text| parse_diskstats(&text, disks))
        .unwrap_or_default()
}

/// Sums sectors read (column 6) and written (column 10) for `disks`; a sector here is
/// always 512 bytes.
fn parse_diskstats(text: &str, disks: &[String]) -> (u64, u64) {
    let mut total = (0, 0);
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 || !disks.iter().any(|d| d == fields[2]) {
            continue;
        }
        let number = |i: usize| fields[i].parse::<u64>().unwrap_or(0);
        total.0 += number(5) * 512;
        total.1 += number(9) * 512;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_keeps_the_newest_samples() {
        let mut s = Series::default();
        for i in 0..CAPACITY + 5 {
            s.push(Some(i as f64));
        }
        assert_eq!(s.last(2), vec![Some(603.0), Some(604.0)]);
        assert_eq!(s.last(10_000).len(), CAPACITY);
        s.push(None);
        assert_eq!(s.latest(), Some(604.0));
        assert_eq!(s.peak(3), Some(604.0));
    }

    #[test]
    fn proc_parsers() {
        assert_eq!(
            parse_cpu_line("cpu  10 0 10 70 10 0 0 0 0 0"),
            Some((20, 100))
        );
        assert_eq!(parse_cpu_line("intr 1 2 3"), None);
        let dev = "Inter-|\n face |\n    lo: 5 0 0 0 0 0 0 0 5 0 0 0 0 0 0 0\n  eth0: 100 1 0 0 0 0 0 0 40 1 0 0 0 0 0 0\n";
        assert_eq!(parse_net_dev(dev, &["eth0".into()]), (100, 40));
        let stats = " 259 0 nvme0n1 1 2 10 4 5 6 20 8\n 259 1 nvme0n1p1 1 2 99 4 5 6 99 8\n";
        assert_eq!(parse_diskstats(stats, &["nvme0n1".into()]), (5120, 10240));
    }

    #[test]
    fn sampling_this_machine_fills_the_series() {
        let mut h = History::default();
        h.sample();
        std::thread::sleep(Duration::from_millis(20));
        h.sample();
        assert_eq!(h.cpu.last(10).len(), 2);
        assert!(h.ram.latest().is_some());
        // Rates start with the second sample.
        assert_eq!(h.net_down.last(10).len(), 1);
    }
}
