//! tuxforge: a terminal dashboard that shows everything about a Linux PC.
//!
//! The modules, from the bottom up:
//! - [`theme`]   colour themes (copied from timesink) and the slot names the UI paints with.
//! - [`config`]  `~/.config/tuxforge/tuxforge.conf`: reading it and saving the theme.
//! - [`privacy`] screenshot mode's rule for hiding hostnames, IPs, MACs and serials.
//! - [`os`]      the distro's identity from `/etc/os-release`.
//! - [`banner`]  the big "tuxforge" title, styled like zerohour's.
//! - [`view`]    the five views and their keys.
//! - [`panel`]   the self-contained cards views are built from, and the card grid.
//! - [`app`]     the app's state and what each key does.
//! - [`ui`]      drawing the state onto the terminal.
//!
//! `main.rs` only sets up the terminal and runs the loop; everything testable lives here.

pub mod app;
pub mod banner;
pub mod config;
pub mod os;
pub mod panel;
pub mod privacy;
pub mod theme;
pub mod ui;
pub mod view;
