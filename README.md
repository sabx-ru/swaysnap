# swaysnap

Mac-style edge snapping for floating windows in Sway, written in Rust. Move a window toward a screen edge, hold briefly to show a static translucent preview, then release to place it. Move along an activated edge to change the target immediately.

**Version 0.3.3 — first public development release.** Built on Debian 13 with Rust 1.85.1 and Sway 1.10.1. All 23 unit tests passed (19 main, 4 input helper). Live testing confirmed mouse/touchpad input, visible scratchpad detection, snapping and opt-in tiling in v0.3.1; v0.3.3 logs confirm edge dwell, immediate left/right target changes and previews on a second output. Full multi-monitor placement and hotplug regression testing are still pending.

## Features

- Floating halves and quarters, plus top-edge floating-to-tiling transition.
- Static Wayland layer-shell preview; no GTK, Qt or animation.
- Configurable 400 ms initial edge dwell; no extra delay along an activated edge.
- Automatic mouse and touchpad discovery via libinput/udev.
- Multi-output geometry through native Sway IPC, without invoking `swaymsg` at runtime.
- Visible scratchpad support, with protection against accidental removal from scratchpad.
- No idle geometry polling and no modifications to Sway itself.

## Behavior

Drag an existing floating window by its title bar or Super+left button (the configured floating modifier). Use either a mouse or a touchpad, including tap-and-drag when recognized by libinput. No manual device selection. Physical seat `seat0` is used; hotplug is managed by libinput's udev context. The independent context enables tapping and tap-and-drag; other libinput settings may differ from Sway.

| Zone | Action |
| --- | --- |
| Left/right edge, upper third | Floating upper-left/right quarter |
| Left/right edge, middle third | Floating left/right half |
| Left/right edge, lower third | Floating lower-left/right quarter |
| Top edge outside a side zone | Disable floating (native tiling) |
| Bottom edge or center | No action |

Side zones take priority. The vertical midpoint of the moving window, not the cursor, determines the third. Edge tolerance uses the actual output boundary; crossing that boundary still counts. The workspace rectangle is used for placement. The monitor comes from the moving container’s current workspace, as reported by Sway, not a fixed screen size. The trigger is still an approximation based on window geometry, not global pointer coordinates. Blue translucent overlay indicates the floating target; green indicates switch to tiling (not the exact resulting tiled rectangle). No animation, focus change, input interception or exclusive space reservation. Hold continuously at an eligible edge for at least 400 ms before the overlay is displayed and the action is armed. The timer belongs to continuous edge contact, not the individual quarter or half. Moving along either side keeps the initial timer and, once armed, switches the target on the next geometry sample without another dwell. The upper corner and central top zones can also be traversed in either direction without restarting the delay. Leaving eligible zones, jumping directly between disconnected edges, changing window, output, workspace or output/workspace geometry, or losing a valid geometry sample resets activation. An unusually long sampling gap (>250 ms) also resets it. Release before activation does nothing. Release after activation applies only if the final plan matches the most recent armed target. The 60 ms polling interval plus IPC/rendering overhead can make the observed initial delay slightly longer than the configured value; subsequent target changes are sampled at the same cadence. A crossing shorter than the delay should not show an overlay or snap. This is sampled window geometry, not a continuous cursor trace. `--no-preview` still enforces the same hold. `--dwell-ms N` accepts 0–5000; zero arms on the first valid sample. `--dry-run` displays previews without applying placement. Visible scratchpad windows are eligible for side snapping. Tiling a scratchpad window removes it from the scratchpad in Sway, so top-edge tiling (and `--tile`) is disabled for such windows by default. Pass `--allow-scratchpad-tile` only if you intentionally want to remove that membership. The top edge does not yet implement tiled-to-floating dragging. Use the existing Sway floating toggle for that direction.

## Requirements and build (Debian 13)

An active Sway Wayland session is required (tested with Sway 1.10.1). If Sway is not installed, install it and start a working Sway session before running swaysnap. For a fresh Debian 13 system, install the runtime libraries and the conventional Rust build toolchain:

```bash
sudo apt update
sudo apt install --no-install-recommends sway libinput10 libudev1
sudo apt install --no-install-recommends git ca-certificates rustc cargo build-essential pkg-config
```

`build-essential` and `pkg-config` are included here as general build prerequisites for a fresh system; they may already be installed. Rust 1.85 or newer is required. The helper links to `libinput.so.10` and `libudev.so.1` directly, so their development packages are not required. GTK, Qt, keyd, rswitch, libinput-tools and ACL utilities are not required by swaysnap. Internet access is needed for the first Cargo dependency download.

```bash
git clone https://github.com/sabx-ru/swaysnap.git
cd swaysnap
cargo test --locked
cargo build --release --locked --bins
./target/release/swaysnap --version
./target/release/swaysnap-input --version
```

Both binaries should report 0.3.3 for this release. If building from an original source ZIP without `Cargo.lock`, run `cargo test && cargo build --release --bins` to generate it first. The repository retains the lockfile for reproducible dependency resolution.

From a terminal inside Sway, check IPC and inspect library dependencies if needed:

```bash
./target/release/swaysnap --check
ldd target/release/swaysnap-input
ldd target/release/swaysnap
```

`--check` verifies Sway IPC, not preview availability. In the Sway configuration, the usual `floating_modifier $mod normal` permits dragging floating windows with the configured modifier and left button. For touchpad tap-and-drag, enable tapping in Sway as appropriate. Reload Sway only if you change its configuration.

## Architecture and installation

Two executables are used:

- `swaysnap-input`: privileged libinput broker. Opens udev-tagged pointer/touchpad event nodes read-only, without grabbing or injecting input. Combined pointer/keyboard devices may be opened internally, but keyboard events are discarded. Only fixed `press`, `release`, `cancel` tokens are sent to stdout; diagnostic messages go to stderr. Device removal or conflicting buttons cancel the pending gesture.
- `swaysnap`: unprivileged program handling Sway IPC, geometry and Wayland previews. Reads tokens from stdin; does not open raw input devices and must not run as root.

Stop existing test instances before installation. Install from the successfully built, trusted source tree:

```bash
sudo install -d -m 0755 /usr/local/libexec
sudo install -o root -g root -m 0755 target/release/swaysnap-input /usr/local/libexec/swaysnap-input
sudo install -o root -g root -m 0755 target/release/swaysnap /usr/local/bin/swaysnap
```

Do not place executables in `/run` if it is mounted with `noexec`. No changes to input group membership, udev permissions, sudoers, setuid or ACLs are necessary.

## Run

Run these commands in a terminal inside Sway as the logged-in desktop user. Start with a preview-only test:

```bash
sudo -v
sudo -n /usr/local/libexec/swaysnap-input --debug | swaysnap --dry-run --debug
```

Drag a floating window by its title bar or with Super+left button (if Super is your configured floating modifier). Hold at an edge for 400 ms, move along the edge to switch zones, and release. The preview should disappear when leaving an eligible edge. Clicks without window movement and quick crossings should not place windows.

Stop with Ctrl+C. To enable actual placement:

```bash
sudo -v
sudo -n /usr/local/libexec/swaysnap-input | swaysnap
```

To diagnose behavior or change the activation delay:

```bash
sudo -v
sudo -n /usr/local/libexec/swaysnap-input --debug | swaysnap --dwell-ms 600 --debug
```

This release runs in the foreground. It does not install services or start automatically. Only the input helper runs with elevated privileges; never run the main program using sudo. Do not make raw combined keyboard/pointer nodes readable by all users.

## Uninstall

Stop both foreground processes with Ctrl+C, then remove the installed binaries:

```bash
sudo rm -f /usr/local/bin/swaysnap /usr/local/libexec/swaysnap-input
```

The project does not write persistent Sway settings or input permissions. The Rust toolchain is only needed for compilation. If it was installed solely for this project and no other software needs it, review `sudo apt -s purge rustc cargo` before removing those packages, then review `sudo apt -s autoremove --purge` separately. Keep runtime libraries required by Sway and other programs. Do not blindly remove shared build tools.

## Options

Pass placement options to the unprivileged program after the pipe. `--dwell-ms N` (default 400, allowed 0–5000), `--threshold N` (default 20), `--margin N`, `--gap N` (default 0), `--inset-left N`, `--inset-right N`, `--inset-top N`, `--inset-bottom N` (default 0), `--no-preview`, `--tile` (experimental: all edge zones tile), `--allow-scratchpad-tile` (opt in to removing scratchpad membership), `--dry-run`, `--debug`, `--check`, `--version`, `--help`.

## Remaining limitations

- Separate privileged helper; foreground operation only, with no bundled systemd service or automatic startup. Hotplug is designed in via libinput udev, but needs verification on the real system. Helper crash/EOF cancels state and exits the main process; no automatic process restart yet.
- Independent libinput context may interpret tapping, button mapping or device configuration differently from Sway. Only seat0 supported. Combined devices may expose keyboard events to the privileged library internally; the user-facing process receives no such events.
- No global cursor coordinates, exact Sway drag events, reverse tiling-to-floating drag, restore-on-drag, or exact tiling preview. A unique focused floating window with sufficient position change is required. Same-output resizes are rejected; cross-output changes in size are allowed. Hidden scratchpad windows, sticky windows, groups and fullscreen windows remain excluded. Geometry is sampled about every 60 ms only during a possible drag. No periodic geometry queries at idle. Preview and final placement are recalculated; the final target must match the most recent sampled armed zone. Compositor may constrain dimensions. The exact output and third can differ from the pointer location because window bounds and midpoint are used. Overlay needs layer-shell and named wl_output v4; if it fails, a warning is logged and snapping can continue without it.
- No Sway patches, keyd, rswitch or swaydock required.
