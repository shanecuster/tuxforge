# tuxforge

A terminal dashboard that shows everything about a Linux PC: like fastfetch, with much more
depth. Written in Rust with [Ratatui](https://ratatui.rs).

It only reports. It never installs, updates or changes anything, and never runs `sudo`.

![Overview](docs/screenshots/overview.png)

<!-- Placeholders: replace the images in docs/screenshots/ with real ones, keeping the file
     names. Press `x` in tuxforge first: it hides the hostname, IP and MAC addresses, serial
     numbers and disk IDs. -->

| | |
| --- | --- |
| ![Hardware](docs/screenshots/hardware.png) | ![Software](docs/screenshots/software.png) |
| ![Updates](docs/screenshots/updates.png) | ![Insights](docs/screenshots/insights.png) |
| ![Commands](docs/screenshots/commands.png) | |

## Views

| View | Shows |
| --- | --- |
| Overview | Distro logo, OS, kernel, desktop, uptime, OS age, and CPU, RAM and disk gauges |
| Hardware | CPU per thread, GPUs, RAM, drives with health and free space, network, temperatures |
| Software | Kernel, and repo, AUR or foreign, Flatpak and AppImage lists |
| Updates | Pending package and firmware updates, and upgrade history |
| Insights | Restic backups, failed services, orphans, snapshots, boot time, leftover config files (`.pacnew`, `.dpkg-dist`, `.rpmnew`) |
| Commands | Shell history: top commands, alias suggestions, new commands, activity |

Graphs fill the spare height, and are hidden first when the window is small. 80 columns or
more is best. Cards that can't apply to your system are hidden, such as AUR updates on
Debian, or Flatpaks when flatpak isn't installed.

## Supported distros

Package lists, updates, orphans and history work with **pacman** (Arch, CachyOS), **apt**
(Debian, Ubuntu), **dnf** (Fedora) and **zypper** (openSUSE), and with distros based on them.
The other views work on any distro. apt, dnf and zypper were tested in Debian 13, Fedora 43
and openSUSE Tumbleweed containers.

- **openSUSE:** zypper's log is only readable by root, so there is no upgrade history, and
  the install history shows when each package last changed. On Tumbleweed, `zypper dup` may
  change more than the updates listed.
- **Fedora relatives with dnf 4** (RHEL 9 and its rebuilds) are untested.

## Install

You need Linux, Rust 1.88 or newer, and a terminal with 24-bit colour and a font that has
braille characters (Ghostty, Kitty, Alacritty, WezTerm and others).

First, git, Rust and a C compiler (Rust needs its linker):

| Distro | Run |
| --- | --- |
| Arch, CachyOS | `sudo pacman -S --needed git rust` |
| Debian, Ubuntu | `sudo apt install git build-essential`, then Rust from [rustup.rs](https://rustup.rs) |
| Fedora | `sudo dnf install git gcc cargo` |
| openSUSE | `sudo zypper install git gcc cargo` |

If your distro's Rust is older than 1.88 (Debian 13's is), use [rustup.rs](https://rustup.rs)
instead. Then build it from source:

```sh
git clone https://github.com/shanecuster/tuxforge
cd tuxforge
cargo install --path . --locked
tuxforge
```

That puts `tuxforge` in `~/.cargo/bin`. If the command isn't found, add that folder to your
`PATH` (in fish: `fish_add_path ~/.cargo/bin`). To try it without installing, use
`cargo run --release`.

**Copying the program to another PC:** a build only runs where glibc is at least as new as
the build needs. One made on an up-to-date Arch or CachyOS needs glibc 2.39 or newer, so it
won't start on Debian 12, Ubuntu 22.04 or openSUSE Leap 15.6 ("GLIBC_2.39 not
found"). Build it from source on that PC instead, with the steps above. `ldd --version`
shows which glibc you have.

To update, run `git pull` and the `cargo install` line again. To remove it, run
`cargo uninstall tuxforge`.

## Keys

| Key | Does |
| --- | --- |
| `o` `h` `s` `u` `i` `c` | Overview, Hardware, Software, Updates, Insights, Commands |
| `1`–`6` | The same views, in order |
| `Tab`, `Shift+Tab` | Next view, previous view |
| `j` / `k`, `↓` / `↑` | Scroll when the footer says “↓ more” |
| `/` | Search the lists; `Enter` keeps the search, `Esc` clears it |
| `r` | Refresh, and check for updates now on the Updates view |
| `t` | Theme picker: move to preview, `Enter` saves, `Esc` cancels |
| `x` | Screenshot mode: hides the hostname, IP and MAC addresses, serials and disk IDs |
| `f` | On Commands: show full history lines, or names only again |
| `q`, `Ctrl+C` | Quit |

## Optional dependencies

Everything here is optional. Without one, its card is hidden, shows less, or says what to
install.

| Package | Adds |
| --- | --- |
| `pacman-contrib` | Repo updates on pacman systems (`checkupdates`); apt, dnf and zypper need nothing extra |
| `paru` or `yay` | AUR updates |
| `flatpak` | Flatpak apps and their updates |
| `fwupd` | Firmware updates |
| `udisks2` | Drive temperature, hours and health |
| `pciutils` | GPU names (`lspci`) |
| `dmidecode` | RAM speed and slots ([see below](#ram-details)) |
| `snapper`, `snap-pac` | Snapshots ([see below](#snapshots)) |
| `restic` | Backups, when run by systemd timers (names go in the settings) |
| `curl` | Public IP, only if you turn it on |

## One-time commands

Two things can only be read by root. tuxforge never asks for it, so you save them to a file
yourself, then press `r`. Create the folder first if it doesn't exist:

```sh
mkdir -p ~/.cache/tuxforge
```

### RAM details

Speed, slots and part numbers. Run it again only if you change your RAM.

```sh
sudo dmidecode -t memory > ~/.cache/tuxforge/memory.txt
```

The file includes your RAM's serial numbers.

### Snapshots

The snapper list. It is only as fresh as the last time you ran this, so the card shows its
age and says when pacman has made newer snapshots since.

```sh
sudo snapper -c root list > ~/.cache/tuxforge/snapshots.txt
```

Without the file, the card shows the snapshots recorded in pacman's log, which may no longer
exist.

## Settings

`~/.config/tuxforge/tuxforge.conf`, in plain `key = value` lines:

| Setting | Default | Meaning |
| --- | --- | --- |
| `theme` | `Everforest` | One of the themes in the `t` picker, which saves it here |
| `restic_units` | `restic-backup, restic-backup-offsite` | The systemd units on the Backups card |
| `public_ip` | `off` | `on` asks an outside service for your public IP |

## Privacy

- Shell history is reduced to command names. Full lines are read only after you press `f`,
  kept in memory, and dropped when you leave the view.
- The network is used only to check for updates, and for the public IP if you turn it on.
- Update checks never touch the system's package lists. They download their own copy: apt's
  (about 20 MB) and zypper's (about 70 MB) go in `~/.cache/tuxforge`, and dnf's in its usual
  `~/.cache/libdnf5`. You can delete them any time.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

[PLAN.md](PLAN.md) has the design and the data sources.

## Credits and licence

MIT. The distro logos come from fastfetch (MIT); see [CREDITS.md](CREDITS.md).
