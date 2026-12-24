//! tuxforge: a terminal dashboard that shows everything about a Linux PC.
//!
//! The modules, from the bottom up:
//! - [`theme`]   colour themes (copied from timesink) and the slot names the UI paints with.
//! - [`config`]  `~/.config/tuxforge/tuxforge.conf`: reading it and saving the theme.
//! - [`privacy`] screenshot mode's rule for hiding hostnames, IPs, MACs, serials and UUIDs.
//! - [`os`]      the distro's identity from `/etc/os-release`.
//! - [`background`] running slow work (D-Bus, lspci, free space) off the main thread.
//! - [`mounts`]  mounted filesystems, and free space checks that can't freeze the screen.
//! - [`hw`]      readers for the Hardware view: GPUs, memory, drives, network, sensors.
//! - [`sw`]      readers for the Software view: kernel, pacman packages, Flatpaks, AppImages.
//! - [`commands`] shell history statistics, names only by default.
//! - [`insights`] failed units, orphans, backups, boot time and .pacnew files.
//! - [`snapshots`] snapper snapshots, from a list you save or pacman's log.
//! - [`updates`] pending repo, AUR, Flatpak and firmware updates (report only), cached.
//! - [`facts`]   small system facts (kernel, uptime, install date) and number formatting.
//! - [`logo`]    the distro logos (art from fastfetch) and picking one.
//! - [`history`] one sample a second of CPU, RAM, GPU, network, disk and temperature.
//! - [`graph`]   braille history charts and smooth bars.
//! - [`widgets`] shared drawing helpers: gauges and label/value rows.
//! - [`footer`]  the key hints line, which wraps instead of cutting labels.
//! - [`banner`]  the big "tuxforge" title, styled like zerohour's.
//! - [`view`]    the five views and their keys.
//! - [`panel`]   the self-contained cards views are built from, and the card grid.
//! - [`panels`]  the real panels, one module per view.
//! - [`app`]     the app's state and what each key does.
//! - [`ui`]      drawing the state onto the terminal.
//!
//! `main.rs` only sets up the terminal and runs the loop; everything testable lives here.

pub mod app;
pub mod background;
pub mod banner;
pub mod commands;
pub mod config;
pub mod facts;
pub mod footer;
pub mod graph;
pub mod history;
pub mod hw;
pub mod insights;
pub mod logo;
pub mod mounts;
pub mod os;
pub mod panel;
pub mod panels;
pub mod privacy;
pub mod snapshots;
pub mod sw;
pub mod theme;
pub mod ui;
pub mod updates;
pub mod view;
pub mod widgets;
