//! tuxforge: a terminal dashboard that shows everything about a Linux PC.
//!
//! The modules, from the bottom up:
//! - [`theme`]   colour themes (copied from timesink) and the slot names the UI paints with.
//! - [`config`]  `~/.config/tuxforge/tuxforge.conf`: reading it and saving the theme.
//! - [`privacy`] screenshot mode's rule for hiding hostnames, IPs, MACs and serials.
//! - [`os`]      the distro's identity from `/etc/os-release`.
//! - [`facts`]   small system facts (kernel, uptime, install date) and number formatting.
//! - [`logo`]    the distro logos (art from fastfetch) and picking one.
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
pub mod banner;
pub mod config;
pub mod facts;
pub mod footer;
pub mod logo;
pub mod os;
pub mod panel;
pub mod panels;
pub mod privacy;
pub mod theme;
pub mod ui;
pub mod view;
pub mod widgets;
