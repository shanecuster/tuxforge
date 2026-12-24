//! Network interfaces from `/sys/class/net`, and their addresses from `getifaddrs`.
//!
//! For each interface: its type (Ethernet, Wi-Fi, VPN, bridge...), whether it's up, its
//! link speed, MAC address, IP addresses and traffic rate. The rate is the change in the
//! byte counters (`statistics/rx_bytes`, `tx_bytes`) between two readings.
//!
//! The public IP lookup contacts an outside service, so it only runs when `public_ip = on`
//! in tuxforge.conf, in a background task.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;

use super::{list_dir, read, read_i64, read_u64};

/// One network interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    /// The kernel's name, e.g. "enp14s0", "wlan0".
    pub name: String,
    /// "Ethernet", "Wi-Fi", "VPN", "Bridge", "Virtual".
    pub kind: &'static str,
    /// Whether the link is up (or "unknown" with addresses, which VPN tunnels report).
    pub up: bool,
    /// Link speed in Mb/s (Ethernet only).
    pub speed: Option<u32>,
    /// The hardware address (hidden in screenshot mode).
    pub mac: Option<String>,
    /// Total bytes received and sent since boot.
    pub bytes: (u64, u64),
}

/// Lists interfaces worth showing: everything except loopback and the per-container
/// `veth` pairs, and virtual interfaces that are down (an idle docker bridge).
pub fn list(addresses: &HashMap<String, Vec<IpAddr>>) -> Vec<Interface> {
    list_dir("/sys/class/net")
        .into_iter()
        .filter(|n| n != "lo" && !n.starts_with("veth"))
        .filter_map(|name| {
            let dir = Path::new("/sys/class/net").join(&name);
            let virtual_ = std::fs::canonicalize(&dir)
                .map(|p| p.starts_with("/sys/devices/virtual"))
                .unwrap_or(false);
            let state = read(dir.join("operstate")).unwrap_or_default();
            let has_address = addresses.get(&name).is_some_and(|a| !a.is_empty());
            // Tunnels (Tailscale, WireGuard) report "unknown"; count them up if they have an
            // address.
            let up = state == "up" || (state == "unknown" && has_address);
            if virtual_ && !up {
                return None;
            }
            let kind = if dir.join("wireless").exists() || dir.join("phy80211").exists() {
                "Wi-Fi"
            } else if dir.join("bridge").exists() {
                "Bridge"
            } else if read(dir.join("type")).as_deref() == Some("65534")
                || dir.join("tun_flags").exists()
            {
                "VPN"
            } else if virtual_ {
                "Virtual"
            } else {
                "Ethernet"
            };
            // `speed` is -1 or an error when the link is down or the driver doesn't know.
            let speed = read_i64(dir.join("speed"))
                .filter(|s| *s > 0)
                .and_then(|s| u32::try_from(s).ok());
            let mac = read(dir.join("address")).filter(|m| m != "00:00:00:00:00:00");
            let bytes = (
                read_u64(dir.join("statistics/rx_bytes")).unwrap_or(0),
                read_u64(dir.join("statistics/tx_bytes")).unwrap_or(0),
            );
            Some(Interface {
                name,
                kind,
                up,
                speed,
                mac,
                bytes,
            })
        })
        .collect()
}

/// Every interface's IP addresses, from the C library's `getifaddrs`. IPv6 link-local
/// addresses (fe80::) are left out: every interface has one and they're rarely useful.
pub fn addresses() -> HashMap<String, Vec<IpAddr>> {
    let mut map: HashMap<String, Vec<IpAddr>> = HashMap::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs allocates a linked list and stores its head in `list`; we only
    // read it, and free it with freeifaddrs exactly once below.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return map;
        }
        let mut node = list;
        while !node.is_null() {
            let entry = &*node;
            node = entry.ifa_next;
            if entry.ifa_addr.is_null() || entry.ifa_name.is_null() {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(entry.ifa_name)
                .to_string_lossy()
                .into_owned();
            // The address family decides which struct `ifa_addr` really points to.
            let ip = match i32::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    IpAddr::from(u32::from_be(sin.sin_addr.s_addr).to_be_bytes())
                }
                libc::AF_INET6 => {
                    let sin6 = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    IpAddr::from(sin6.sin6_addr.s6_addr)
                }
                _ => continue,
            };
            if let IpAddr::V6(v6) = ip
                && v6.segments()[0] & 0xffc0 == 0xfe80
            {
                continue;
            }
            map.entry(name).or_default().push(ip);
        }
        libc::freeifaddrs(list);
    }
    // IPv4 first, then IPv6, so the familiar address leads.
    for ips in map.values_mut() {
        ips.sort_by_key(|ip| ip.is_ipv6());
    }
    map
}

/// Bytes per second from two counter readings `seconds` apart. A counter that went
/// backwards (interface reset) gives 0.
pub fn rate(before: u64, after: u64, seconds: f64) -> u64 {
    if seconds <= 0.0 {
        return 0;
    }
    (after.saturating_sub(before) as f64 / seconds) as u64
}

/// The machine's public IP address from api.ipify.org, which returns it as plain text.
/// Uses `curl` with a 5-second limit. Only called when `public_ip = on`, in a background
/// task. `None` when curl is missing or the lookup fails.
pub fn public_ip() -> Option<String> {
    let out = std::process::Command::new("curl")
        .args(["-fsS", "--max-time", "5", "https://api.ipify.org"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Only accept something that really is an IP address.
    (out.status.success() && text.parse::<IpAddr>().is_ok()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_handle_resets_and_zero_time() {
        assert_eq!(rate(1000, 3000, 2.0), 1000);
        assert_eq!(rate(3000, 1000, 1.0), 0);
        assert_eq!(rate(0, 1000, 0.0), 0);
    }

    #[test]
    fn this_machine_has_addresses_and_no_link_local_ones() {
        let map = addresses();
        // Loopback always has 127.0.0.1.
        assert!(
            map.get("lo")
                .is_some_and(|ips| ips.iter().any(|ip| ip.is_loopback()))
        );
        for ips in map.values() {
            for ip in ips {
                if let IpAddr::V6(v6) = ip {
                    assert_ne!(v6.segments()[0] & 0xffc0, 0xfe80);
                }
            }
        }
    }

    #[test]
    fn listing_skips_loopback() {
        assert!(list(&addresses()).iter().all(|i| i.name != "lo"));
    }
}
