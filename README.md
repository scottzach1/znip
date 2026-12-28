<h1 align="center">
  <img src="docs/media/banner.webp" alt="znip: CleanShot-like screenshot and recording tool for Linux (Wayland)">
</h1>

<p align="center">
  <a href="https://github.com/scottzach1/znip/actions/workflows/checks.yml"><img src="https://github.com/scottzach1/znip/actions/workflows/checks.yml/badge.svg?branch=main" alt="Checks"></a>
  <a href="https://github.com/scottzach1/znip/actions/workflows/tests.yml"><img src="https://github.com/scottzach1/znip/actions/workflows/tests.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="https://github.com/scottzach1/znip/releases"><img src="https://img.shields.io/github/v/release/scottzach1/znip" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/scottzach1/znip" alt="Licence"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-stable-orange" alt="Rust, stable"></a>
</p>

znip is a Wayland screenshot and screen recording tool written in Rust, inspired by CleanShot on macOS. Trigger a capture from a hotkey and it appears as a floating card in the corner of your screen, where you can drag it into an app, copy it, annotate it, or save it when you are ready.

It is built for keyboard-driven tiling Wayland setups, specifically [river](https://codeberg.org/river/river) with [zbspwm](https://github.com/scottzach1/zbspwm), with screen and region capture also working on Sway.

<p align="center">
  <img src="docs/media/drag.webp" width="720" alt="A chart in a report is selected with crosshairs. It appears as a card in the bottom-left corner, is dragged into a chat window next to the report, and arrives there as an image.">
</p>

## What it does

**One shortcut for windows and regions.** `znip select` freezes the screen so you can click any window or drag out a region. Dragging closely around a window snaps to it automatically. Captures stack in the corner until you act on them or close them.

<p align="center">
  <img src="docs/media/copy.webp" width="720" alt="Two windows are clicked one after the other and stack as cards in the corner. Clicking Copy on one card puts the screenshot on the clipboard, and it is pasted into a chat window.">
</p>

**Quick markup and redaction.** Click the pencil icon on a card to open `znip-edit`, a separate lightweight editor for cropping, drawing arrows and boxes, adding outlined text, numbering steps, and blacking out sensitive details. Clicking **Done** updates the card in place.

<p align="center">
  <img src="docs/media/edit.webp" width="720" alt="Clicking the pencil icon on a card opens the editor. An arrow is drawn pointing to the highest bar of a chart, the words best week are typed beside it, the numbers 1 to 3 are placed in circles on the chart, and two email addresses are covered with a solid black box. Clicking Done updates the card.">
</p>

**Drag and drop.** Drag a card straight into a chat client, file manager, or terminal. The target receives a PNG file (or image data) and the card closes once the drop finishes.

**Screen recording.** `znip record` records the window you click or the region you drag out, with the system audio, your microphone, and your camera if you want. A frame shows what is recorded, and you can move it, move your camera, or pause at any time. When you stop, the video is a card too: copy it, save it, or drag it into a chat. [More on recording](#recording)

<p align="center">
  <img src="docs/media/record.webp" width="720" alt="A chart is selected to be recorded. On the bar at the bottom the camera is switched on, and a small picture of a person appears in the corner of the region. After a click on the red button a red frame surrounds the region, and the rest of the screen is darker. The picture of the camera is dragged to the other side while a clock runs. A click on the clock stops the recording, which appears as a card.">
</p>

**Safe persistence.** Waiting captures live in `$XDG_RUNTIME_DIR` and come back if the background daemon restarts, though they are cleared on logout. Recordings wait on disk and also survive a reboot.

## Status and known limits

znip is in daily use on one machine. Multi-monitor layouts, mixed and fractional scales, and rotated displays are tested automatically in headless Sway, but have not yet been tested on physical multi-monitor hardware.

| Compositor | Screen and region capture | Window capture |
|---|---|---|
| [river](https://codeberg.org/river/river) 0.5.2+ with [zbspwm](https://github.com/scottzach1/zbspwm) | Yes | Yes |
| Sway (tested on 1.12) | Yes (`znip screen` needs `--output` with multiple monitors) | Not yet |
| Other compositors with `ext-image-copy-capture-v1` and `wlr-layer-shell` (e.g. Hyprland) | Expected to work, untested | Not yet |
| GNOME, KDE | No | No |

Key limitations:

- Window capture requires a supported window manager (`zbspwm`). Without one, `znip window` fails and `znip screen` requires `--output` when more than one monitor is connected.
- Under wlroots 0.20, captured windows are rendered onto an opaque black background (no transparent corners) and captured at scale 1 even on HiDPI monitors. Regions and full-screen captures keep full native resolution.
- Chrome running under XWayland ignores dragged cards (Wayland Chrome and Firefox under either backend work). Sandboxed apps such as Flatpak may block dragged file URIs, though apps accepting raw PNG drops still work.

See [docs/scope.md](docs/scope.md#known-limits) for the full list of known limits.

## Requirements

- **Arch Linux**, or another x86_64 distribution if you [build it yourself](CONTRIBUTING.md#building)
- **A supported Wayland compositor**: river 0.5.2+ with a current [zbspwm](https://github.com/scottzach1/zbspwm) for full support, or Sway / another compositor implementing `ext-image-copy-capture-v1` and `wlr-layer-shell` for screen and region capture
- **OpenGL** for the `znip-edit` editor window
- **`ffmpeg`** (optional, needed to record)
- **`libnotify`** and a notification daemon (optional, needed to show error notifications when `znip` is invoked from a hotkey)

## Installing

Download the package of the [latest release](https://github.com/scottzach1/znip/releases/latest) and install it, along with everything it needs:

```sh
curl -fLO https://github.com/scottzach1/znip/releases/latest/download/znip-x86_64.pkg.tar.zst
sudo pacman -U znip-x86_64.pkg.tar.zst
```

Then [bind it to hotkeys](#using-it).

If you installed an older copy by hand, remove it, as it can come first in your `PATH`: `rm -f ~/.local/bin/znip ~/.local/bin/znip-edit`.

To build the package yourself instead:

```sh
git clone https://github.com/scottzach1/znip
cd znip/packaging
makepkg -si
```

### Updating

`pacman -Syu` does not update znip. Run the two commands above again for the newest release, then stop the running daemon so the next capture starts the new version:

```sh
znip quit
```

Waiting cards return automatically when the new daemon starts. Any screenshot currently held in the clipboard is lost unless a clipboard manager (such as `cliphist`) has saved it.

If you use an AUR helper such as `paru`, add `IgnorePkg = znip` under `[options]` in `/etc/pacman.conf`. znip is not on the AUR, and the helper would otherwise offer anything published there under that name as an update. `pacman -U` still works.

### Uninstalling

```sh
znip clear   # discards captures that are still waiting
znip quit
sudo pacman -R znip
```

Optionally remove `~/.config/znip`, your hotkey bindings, and `~/.cache/znip-tools` if you ran the development checks. Saved screenshots and recordings are not touched.

## Using it

Bind `znip` commands to hotkeys in your compositor or hotkey daemon. With `zbspwm`, add bindings to your `sxhkdrc` (read from `~/.config/sxhkd/` unless overridden with `--sxhkdrc`):

```sh
# Click a window or drag a region; dragging near a window's edges snaps to it
super + shift + s
	znip select

# Record a window or a region; press it again to start, and to stop
super + shift + r
	znip record

# Pause the recording, or go on
super + shift + p
	znip pause

# Focused window, or hold ctrl to click a window
super + {_,ctrl + }Print
	znip window {_,--pick}

# Focused monitor
Print
	znip screen
```

Reload `zbspwm` with `bspc wm -r` to apply the changes.

On Sway, where only screens and regions can be captured, add to your config:

```
bindsym Mod4+Shift+s exec znip region
bindsym Mod4+Shift+r exec znip record
bindsym Mod4+Shift+p exec znip pause
bindsym Print exec znip screen
```

### Working with cards

- Hover over a card to reveal **Copy**, **Save**, **Edit** (pencil), and **Close**.
- Drag a card directly into another program to drop it as a PNG or MP4 file.
- Press `Escape` or right-click to cancel an active selection.
- Run `znip clear` to close every waiting card and discard unsaved captures.
- Pass `--copy` or `--save` to any capture command to copy or save immediately (`--save` prints the saved path to stdout).

Waiting cards survive a daemon restart, but are cleared when you log out, except for recordings.

### Recording

`znip record` lets you click a window or drag out a region while the screen goes on. A bar at the bottom of the screen then has switches for the system audio, the microphone and the camera, and it keeps your last choices. Click the red button, or run `znip record` again, to start. The cross cancels it. `znip record --now` starts without the bar and with the last choices, the camera too.

A red frame and a control with the time stay around the region, and the rest of the screen is a little darker. None of that is in the video. Click the time on the control, or run `znip record` again, to stop.

- The left button of the control, or `znip pause`, pauses the recording and goes on with it. While it is paused, the frame is grey, the rest of the screen is as bright as always, and nothing from that time is in the video. The camera and the microphone stay on meanwhile.
- The result is an MP4 file (H.264) with the mouse pointer, and one sound track if you chose any sound. That comes from the default output and input of PulseAudio, or of PipeWire with `pipewire-pulse`.
- The picture of the camera is in a box with round corners inside of the region. Drag it wherever you like in there, before or while you record. With several cameras, click the switch again for the next one.
- Drag the frame to move the region, before or while you record. The video keeps its size and shows what is in the region at that moment.
- The region does not follow a window that moves, and whatever covers it is recorded too.
- If the region leaves no room for the control, such as a window that fills the screen, use the hotkeys to pause and stop.
- **Copy** puts the file on the clipboard for chat apps, browsers and file managers. A recording cannot be edited.

### Editing a capture

Click the pencil icon on the card of a screenshot to open `znip-edit`:

- **Tools:** `c` Crop, `a` Arrow, `b` Box, `t` Text, `n` Number, `h` Hide (solid black redaction)
- **Numbers:** each click places the next number in a circle. Click a number again to count it up, or scroll to change it either way; the next one continues from there.
- **Colours:** `1`–`4`
- **Actions:** `Ctrl+Z` Undo, `Ctrl+Enter` Done, `Escape` Cancel current stroke (or close if there are no edits)

To float and center the editor window in `zbspwm`, add this rule to your `bspwmrc`:

```sh
bspc rule -a znip-edit state=floating center=on
```

See [docs/scope.md](docs/scope.md#commands) for every command and exit code.

### Settings

Create `~/.config/znip/config.toml` (or `$XDG_CONFIG_HOME/znip/config.toml` if set). Every field is optional; unknown keys are rejected. Without a config file, these defaults apply:

```toml
[save]
directory = "~/Pictures/Screenshots"
filename = "{app}_%Y-%m-%d_%H-%M-%S"  # {app} is "screen" or "region" without a window

[after_capture]
copy = false
save = false

[cards]
position = "bottom-left"  # or bottom-right, top-left, top-right
max_visible = 5           # older ones wait out of sight
timeout = 0               # seconds until a card closes, 0 for never
close_after_use = true    # after Copy, Save, or dropping it on a program

[recording]
directory = "~/Videos/Recordings"
fps = 30                  # at most, up to 60
dim = 30                  # how much darker the rest of the screen is, in percent, 0 for not at all
frame = 3                 # how thick the frame around the region is, in pixels, up to 8
```

Changes take effect on the next capture and update open cards as well. The save directory is created automatically when needed.

## Documentation

- [docs/scope.md](docs/scope.md) — commands, exit codes, configuration, scope, and known limits
- [docs/architecture.md](docs/architecture.md) — Wayland protocols, daemon lifecycle, clipboard, dragging, and editor design
- [docs/code-layout.md](docs/code-layout.md) — crate structure, core types, capture pipeline, and threading
- [docs/security.md](docs/security.md) — threat model, privacy caveats, and automated security checks

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for bug reports, building, tests, and pull requests.

To report a security issue privately, see [SECURITY.md](SECURITY.md).

## Licence

znip is licensed under BSD-2-Clause; see [LICENSE](LICENSE).

The package also has the licences of the libraries it is built with, in `/usr/share/licenses/znip`. `znip-edit` embeds Liberation Sans Bold under the SIL Open Font License 1.1; see [crates/edit/src/LiberationSans-LICENSE](crates/edit/src/LiberationSans-LICENSE).
