# swaysnap

Lightweight cursor-based edge snapping for floating windows in Sway, written in Rust. Drag a floating window to a screen edge, hold briefly for a translucent preview, and release to place it.

**Version 0.3.6. Requires Sway 1.11 or newer with cursor capture support.** Tested on Debian 13 with Sway 1.12. For Sway 1.10.x, use an older window-edge-based version.

## Features

- Cursor-based activation with configurable edge width and dwell time.
- Floating halves and quarters; top-edge transition to native tiling.
- Static Wayland layer-shell preview with immediate target changes along an armed edge.
- Multiple outputs, including fractional scaling; automatic mouse and touchpad discovery on `seat0`.
- Persistent Sway IPC, selective JSON decoding, and event-driven sampling; no periodic geometry polling at idle.
- No Sway patches, GTK, Qt, screen image capture or input injection.

## Requirements

- Linux, an active Sway 1.11+ Wayland session, `seat0` with pointer capability.
- Wayland protocols `ext_image_copy_capture_manager_v1`, `ext_output_image_capture_source_manager_v1`, named `wl_output` v4; layer-shell for previews.
- Rust 1.85 or newer and Cargo for building; libinput and libudev at runtime.

Debian 13 stable originally ships Sway 1.10.1. Install a compatible compositor separately before using this version; avoid blindly mixing distribution releases.

```bash
sudo apt install --no-install-recommends git ca-certificates rustc cargo build-essential pkg-config libinput10 libudev1
```

## Build and install

```bash
git clone https://github.com/sabx-ru/swaysnap.git
cd swaysnap
cargo test --locked
cargo build --release --locked --bins
./target/release/swaysnap --version
./target/release/swaysnap-input --version
```

Stop any existing instances before installing both binaries from the same trusted build. Do not install a test build with the `mock-cursor` feature.

```bash
sudo install -d -o root -g root -m 0755 /usr/local/libexec
sudo install -o root -g root -m 0755 target/release/swaysnap-input /usr/local/libexec/swaysnap-input
sudo install -o root -g root -m 0755 target/release/swaysnap /usr/local/bin/swaysnap
swaysnap --check
```

Run `--check` inside Sway as the desktop user. Both binaries should report 0.3.6. The check verifies IPC and cursor protocol setup, not actual pointer events or overlay rendering.

## Usage

Run inside Sway, as your normal user. Only the input broker needs elevated privileges.

```bash
sudo -v
sudo -n /usr/local/libexec/swaysnap-input | swaysnap --threshold 15 --dry-run
```

Stop with Ctrl+C. Remove `--dry-run` to enable placement:

```bash
sudo -v
sudo -n /usr/local/libexec/swaysnap-input | swaysnap --threshold 15
```

Move an existing floating window using its title bar or the Sway floating modifier plus left mouse button (often Super+left button). Move the **cursor** into a zone and hold for 400 ms by default, then release. Moving along an armed edge changes the preview without another dwell. Leaving the zone cancels activation.

| Cursor zone | Action |
|---|---|
| Left/right edge, upper third | Upper-left/right floating quarter |
| Left/right edge, middle third | Left/right floating half |
| Left/right edge, lower third | Lower-left/right floating quarter |
| Top edge outside a side zone | Switch to native tiling |
| Bottom edge outside a side zone, or center | No action |

Side zones take priority. The cursor hotspot determines activation and the vertical third; the workspace rectangle determines placement. The blue overlay shows floating placement; green indicates tiling, not the exact resulting tiled rectangle.

## Options

| Option | Description |
|---|---|
| `--threshold N` | Width of cursor activation strip in logical pixels (default 20; 1–500) |
| `--dwell-ms N` | Initial continuous hold in milliseconds (default 400; 0–5000) |
| `--margin N` | Outer placement margin (default 0) |
| `--gap N` | Gap between halves and quarters (default 0) |
| `--inset-left N`, `--inset-right N`, `--inset-top N`, `--inset-bottom N` | Additional placement insets (default 0) |
| `--tile` | Experimental: switch to tiling at any eligible edge |
| `--allow-scratchpad-tile` | Permit tiling a visible scratchpad window, removing its scratchpad membership |
| `--no-preview` | Disable overlay; retain dwell |
| `--dry-run` | Preview and log actions without placing windows |
| `--debug` | Detailed gesture and geometry diagnostics |
| `--check`, `--version`, `--help` | Check environment, version or options |

## Optional autostart

For passwordless startup, grant **only** the installed, root-owned input broker with no arguments via a narrow sudoers rule. This grants the selected trusted user permission to run that privileged program without a password. Do not grant unrestricted sudo access or access to all input devices.

```bash
sudo visudo -f /etc/sudoers.d/swaysnap
```

Insert the following, replacing `YOUR_USER` with your actual login name:

```sudoers
YOUR_USER ALL=(root) NOPASSWD: /usr/local/libexec/swaysnap-input ""
```

Validate using `sudo visudo -c`. Keep the broker and its parent directories root-owned and not writable by ordinary users. Only install trusted code at this path.

Add one line to `~/.config/sway/config` (adjust the threshold as desired):

```text
exec sh -c 'sudo -n /usr/local/libexec/swaysnap-input | /usr/local/bin/swaysnap --threshold 15'
```

Use `exec`, not `exec_always`, to avoid duplicate processes on configuration reload. Do not launch a second instance manually. Autostart takes effect on the next Sway login. No `--dry-run` or `--debug` is needed for normal use.

## Architecture and limitations

The privileged `swaysnap-input` broker uses libinput/udev to read pointer devices without grabbing or injecting input. It forwards only fixed protocol tokens (`ready-v2`, `press`, `motion`, `release`, `cancel`). The main program is unprivileged. It obtains actual cursor coordinates via Wayland cursor-only capture metadata, without requesting image frames, and uses Sway IPC to identify a moving floating window and apply placement. Cursor tracking is created on demand during movement; it is not active in the idle loop. A persistent IPC connection is reused and re-established after failures on subsequent requests. Placement commands are not automatically replayed. Preview connections are reused during a drag.

A valid moving window and matching cursor output are required. Hidden scratchpad, sticky, fullscreen and grouped windows are excluded. Independent libinput and Wayland event streams are not atomic, and very short unsampled movements may be missed. Tiled-to-floating dragging and restore-on-drag are not implemented. Compositor constraints can affect final dimensions. Sway 1.11 is the protocol-based minimum; live validation was performed on 1.12. Multi-seat and live output changes are not fully validated.

## Validation

On Debian 13 / Sway 1.12, the development build passed 52 automated tests (33 Rust unit tests, 15 mock IPC integration tests, 4 trace parser tests). The interactive benchmark measured approximately 7.72 MiB combined RSS, 0.00% CPU at idle and 0.55–1.20% of one logical CPU during active window movement/zone scenarios. These are observations from one machine, not guarantees. No idle GET_TREE requests or new Sway IPC connections were observed in the measured scenarios. External diagnostic scripts and build outputs are not required for installation; the Rust unit tests remain in the source.

## Uninstall

Remove the autostart line from the Sway configuration, stop the running instance (e.g. `pkill -x -u "$(id -u)" swaysnap`), then remove the two installed files and the optional dedicated sudoers rule if you created it solely for swaysnap:

```bash
sudo rm -f /usr/local/bin/swaysnap /usr/local/libexec/swaysnap-input
sudo rm -f /etc/sudoers.d/swaysnap
sudo visudo -c
```

Do not remove shared runtime libraries required by Sway or other applications.
