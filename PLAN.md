# Tuxforge build plan

Dec 23, 2026 · @Shane Custer

## Goal and scope

Tuxforge is a Rust and Ratatui dashboard that shows everything about a Linux PC, like fastfetch with much more depth.

- **Runs on:** any Linux system. Windows and macOS are out of scope.
- **Changes nothing:** it reports updates and firmware but never installs them.
- **Missing data:** a panel says “not available” when a tool or sensor is absent.
- **Look:** the theme switcher from your other apps, with Everforest as the default.
- **Tab title:** you launch it by hand in a Ghostty tab, and it renames that tab to “tuxforge” the same way your other three apps do.

## Views and controls

Six views, switched the way zerohour switches between events and stats. Each view is built from self-contained panels, so a new statistic can be added later without reworking the others.

| View | Shows |
| --- | --- |
| Overview | ASCII logo, OS, kernel, desktop, uptime, OS age, CPU, RAM and disk gauges |
| Hardware | CPU per core, GPUs, RAM, drives with used and free space, network and IP addresses, temperatures |
| Software | Kernel, and repo, AUR, Flatpak and AppImage lists with counts and search |
| Updates | Pending package and firmware updates, with the time last checked |
| Insights | Last restic backups, failed services, orphan packages, snapshots, boot time and `.pacnew` files |
| Commands | Recent history (searchable), top commands and subcommands, alias suggestions, commands new this week, and shell activity |

- **Keys:** `o` Overview, `h` Hardware, `s` Software, `u` Updates, `i` Insights, `c` Commands (`1`–`6` and `Tab` also work), `f` full history lines on the Commands view, `t` theme, `r` refresh, `/` search, `x` screenshot mode, `q` quit.
- **Footer:** labels every key: `o overview · h hardware · s software · u updates · i insights · c commands`, then `t theme · r refresh · / search · x screenshot · q quit`. When it doesn't fit on one line it wraps, preferring a break between the view keys and the rest, and never cuts a label. “↓ more (j/k)” is part of the footer, in bold accent rather than a warning colour, and wraps with it, so it can’t cover a hint.
- **Visuals:** braille history graphs, a per-core heatmap, color-coded gauges and cards that reflow on small terminals.
- **Graphs fill the window:** graph cards sit below the other cards and stretch to the bottom of the window. Overview: CPU, RAM, network and CPU temperature history. Hardware: CPU, GPU, network and disk activity. Software: the 10 largest packages as bars, and installs per month (from `pacman.log`, square-root scale) with the recently installed packages. History charts are braille, one sample a second for up to ten minutes, in the matching card’s colour with a top-to-bottom fade; the app samples whatever view is shown, so graphs are ready when you switch. When the window is too small, whole rows of graphs are hidden before any other card shrinks.
- **Card layout:** every card is measured at the width it is drawn, so none has spare or missing lines (cards sharing a row are as tall as the tallest). Inside a card, a list follows its summary directly, and one blank line goes before each new section. Names, versions and commands wrap or get shorter wording before anything is cut with “…”. A card with room for less than one line at the bottom waits below the edge.
- **Text colours:** labels and headline names are bold in the card’s colour, names in lists are plain in it, numbers are bold, notes are muted, and green, yellow and red only mean health or load.
- **Card colours:** each view’s cards all differ. Graphs use the matching Hardware card’s colour; on the Overview, System takes the GPUs colour and Usage the Drives colour. The repo bar gives each repo its own colour: the theme’s six card colours, then lighter versions of them.
- **Software view:** the Kernel card shows the running and installed kernels, the scheduler (the kernel’s own, or a loaded sched_ext one), preemption and tick rate, the boot parameters, and “Reboot needed” when the running kernel was upgraded. It is the view’s seventh card, so its colour is a light tint of the Drives colour. The Repo card shows counts, a bar of how packages split between repos, and the explicitly installed packages; the AUR and foreign, Flatpaks and AppImages cards list theirs. Lists read down in columns and stop at 12 rows with a “+ N more” line. A `/` search filters every card by name (Flatpaks by app ID too), highlights the match, and makes the Repo card search dependencies as well. Packages load once in the background, on first visit and on `r`.
- **Updates view:** report only, never installs. A Status card shows the total and each source’s count, when it was checked, the last full system upgrade (from `pacman.log`), and “Reboot needed” when the running kernel was upgraded. Then a card each for repo, AUR, Flatpak and firmware updates (“old → new”, searchable), and an Upgrade history graph (upgrades per week, recently upgraded) filling the spare height. Opening the view checks only sources whose cached answer is over an hour old, a failure over ten minutes old, or a missing tool; `r` checks them all. While the view is open, checks repeat hourly, and the repo and AUR checks re-run when `pacman.log` changes.
- **Insights view:** Snapshots gets the full width, so pacman commands wrap instead of being cut. Backups (each restic unit’s last run, result, duration, next run), Failed services (system and user, with each manager’s state), Orphans and Snapshots (the list you saved with its age and the command to update it; without it, the snapshots `pacman.log` recorded, which may no longer exist). Boot time (the last boot’s stages as one bar, and the slowest services) and `.pacnew` / `.pacsave` files under `/etc` fill the spare height. Orphans, snapshots, boot time and `.pacnew` files are read on visit, on `r` and every 10 minutes; services and backups every minute while the view is open. Units named after devices are left out of the slowest services, since their names carry disk serials and UUIDs.
- **Commands view (`c`):** Recent history (searchable), Top commands, Top subcommands (only for tools like git and cargo, and only words that look like subcommand names), Alias suggestions (most keystrokes saved, never a name that already exists), New this week (first used in the last 7 days), and Shell activity (per day and busiest hours) filling the spare height. Command names only by default. `f` reveals full lines in Recent history: they are read only then, kept in memory only, and dropped when `f` is pressed again, screenshot mode turns on, or you leave the view; screenshot mode refuses `f`. Nothing from the history is saved or cached. The history files are checked every 30 seconds and re-read only when they change.
- **Screenshot mode:** hides IP and MAC addresses, serial numbers, the hostname, and disk UUIDs in the boot parameters.
- **Logo:** matches the detected distro (CachyOS, Debian, Ubuntu, Fedora, openSUSE, or one based on them), with Tux as the fallback.
- **Hidden cards:** a card that can’t apply is left out: AUR updates without pacman, Flatpaks without flatpak, Snapshots without snapper set up, service cards without systemd, Upgrade history where upgrades aren’t on record. A card whose check failed, or that only needs a tool installing, stays and says so; Firmware always stays.
- **Title:** a big “tuxforge” at the top, styled like zerohour’s: 3 rows of half-block letters with a gradient from the theme’s `accent` to `banner_end`, and a muted tagline (distro · date) under it. When the window is under 30 rows or 60 columns, it shrinks to a bold “tuxforge” at the start of the tab line.

## Data sources and permissions

The whole app runs as a normal user and never runs `sudo`. These sources were confirmed on your machine in step 1.

| Data | Source | Note |
| --- | --- | --- |
| CPU, RAM use, uptime, network | `sysinfo` crate, `/proc`, `/sys` |  |
| OS and logo | `/etc/os-release` |  |
| OS age | Creation time of `/`, or first `pacman.log` entry | Estimate |
| RAM speed and slots | `~/.cache/tuxforge/memory.txt`, which you create once with `sudo dmidecode -t memory` | If missing, the panel shows that command. Serials hidden in screenshot mode. |
| RAM temperatures | `spd5118` hwmon sensors | Readable without root |
| GPUs | `/sys` (`amdgpu`, `i915`/`xe`, `nouveau`/`nvidia`), `lspci` | NVIDIA cards listed with basic info; NVML skipped in v1 |
| Drives and health | `/sys`, mounts, UDisks2 over D-Bus | UDisks2 gives NVMe temperature, power-on hours and warnings without root. USB drives (like the RP2040 macropad) are labeled removable. |
| Mounts and free space | `/proc/self/mounts`, then `statvfs` in a background thread per mount | The list never touches the mounts. A space check still running after 2 s shows “not responding”, so a dead network share can’t freeze the screen. Removable and network mounts are listed and labelled on the Hardware view; the Overview shows local disks only. |
| Repo and AUR packages | pacman’s local database (`/var/lib/pacman/local/*/desc`), and `pacman -Sl` for each package’s repo | Read directly: faster than `pacman -Qi`, and it gives descriptions, sizes and explicit/dependency. A package in no synced repo is foreign, as with `pacman -Qm`, so this also lists other non-repo installs. |
| Kernel | `/proc/version`, `/proc/cmdline`, `/proc/config.gz`, `/sys/kernel/sched_ext`, `/usr/lib/modules/*` | The kernel doesn’t name its default scheduler, so EEVDF, CFS or BORE is worked out from the version and build options. Preemption is the built-in default or a `preempt=` parameter; the live setting needs root. The reboot check misses a rebuild with the same version number. |
| Flatpaks | `flatpak list` | Apps listed; runtimes counted |
| AppImages | `~/Applications`, `~/AppImages`, `~/.local/bin`, `~/bin`, `~/Downloads`, `~/Desktop`, `/opt`, and `Exec=` lines in `~/.local/share/applications` | A file counts by its `.AppImage` name or by the AppImage mark in its header. No central registry, so some may be missed. |
| Package updates (apt, dnf, zypper) | `apt-get update` and a simulated `dist-upgrade` on private lists, `dnf check-upgrade`, `zypper --cache-dir … list-updates` | None needs root or touches the system’s lists: apt’s and zypper’s copies are in `~/.cache/tuxforge`, dnf’s in `~/.cache/libdnf5`. |
| Package updates (pacman) | `checkupdates`, `paru -Qua` (else `yay -Qua`), `flatpak remote-ls --updates` | `checkupdates` is in `pacman-contrib` and syncs a temporary copy of the databases, so the system’s own are never touched. Each check runs in its own background task with input closed. Results are cached in `~/.cache/tuxforge/updates-*.json`. |
| Firmware | `fwupdmgr get-updates` | Only hardware its vendors support. Shows “not available” when `fwupd` is absent. |
| Restic backups | `systemctl show` on the services, `systemctl list-timers --output=json` for last and next runs, the journal as a fallback | Each unit is looked up as a user unit first, then a system one. Last run, result, duration and next run. “Overdue” when more than twice the timer’s interval has passed. Unit names set in `tuxforge.conf`, defaulting to `restic-backup` and `restic-backup-offsite`. |
| Failed services | `systemctl --failed` and `is-system-running`, system and user |  |
| Orphans | `pacman -Qdtq`, sizes from the local database |  |
| Snapshots | `~/.cache/tuxforge/snapshots.txt`, which you create with `sudo snapper -c root list > ~/.cache/tuxforge/snapshots.txt` | Only root can list snapshots. If missing, the panel shows that command and the snapshots snap-pac recorded in `pacman.log`. Limits come from `/etc/snapper/configs/root`. |
| Command counts | fish history and `~/.bash_history` | Names only, never arguments. Each line is split at unquoted pipes, `;` and `&`. Leading `VAR=value`, `sudo` and wrappers (`and`, `or`, `time`, `command`, `exec`, `nohup`, `env`) are skipped. Only names that are real commands count: on `PATH`, fish functions and builtins, bash builtins, bash aliases. |

pacman, apt, dnf and zypper sit behind one interface (`src/sw/manager.rs`), picked from `os-release` and what is installed. A check that couldn’t reach every repo counts as failed, even where the tool itself exits 0 (apt, dnf and zypper all can). A public IP lookup contacts an outside service, so it stays off unless you turn it on.

## Build steps

Each step ends with something you can run, and gets its own commit.

1. Inspect your machine and the tuxwire and zerohour theme switchers, report back, then wait for your go-ahead.
2. Build the app shell: views, panel structure, keys, themes and the tab title.
3. Add the Overview view with the logo and live gauges.
4. Add the Hardware view.
5. Add the Software view.
6. Add the Updates view, running checks in the background so the screen never freezes.
7. Add the Insights view. The command count reads your shell history and keeps command names only, never arguments.
8. Polish: graphs, small-terminal layouts and screenshot mode.
9. Add apt, dnf and zypper support.

**Possible later additions:** boot time, `.pacnew` files, Tailscale, Docker containers, open ports and anything else you think of.

## Build rules and open questions

- Comment every section of code to explain what it does.
- Make a separate commit for each step.
- After every commit, `cargo test`, `cargo clippy -- -D warnings` and `cargo fmt --check` pass.
- Never merge, push, or delete branches or tags; you merge after testing.
- Use only named tmux sessions, and close only the ones Claude created.
- Keep hostnames, credentials and private URLs out of the repo.

To settle before step 2:

- [x] Theme key: a zerohour-style picker. Moving previews the theme, `Enter` saves, `Esc` cancels.
- [x] Themes: timesink’s colour slots and its 8 themes, Everforest default. The theme code is copied in, not shared.
- [x] Settings live in a plain `~/.config/tuxforge/tuxforge.conf` (`key = value`).
- [x] One crate, no core/tui split.
- [x] RAM details come from a cache file you create once; the app never runs `sudo`.
- [x] `fwupd` will be installed, but its absence is still handled.
- [x] NVML is skipped for v1; NVIDIA cards are still listed with basic info.
- [x] Command counts read fish and bash history (rules in the table above).
- [x] Restic: last run and result for both timers, with configurable unit names.
- [x] The removable RP2040 macropad is labeled removable, not shown as a normal drive.
- [x] Name settled: tuxforge. A PC game on GitHub shares it, with no match found on crates.io or the AUR.
- [x] Version one adds command counts, failed services, orphan packages and last restic backup.
