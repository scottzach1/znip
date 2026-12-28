# Scope

znip is a Wayland screenshot and screen recording tool inspired by CleanShot on macOS. Every capture waits as a floating card in the corner of the screen until you copy, save, edit, drag, or close it.

## Principles

1. **CleanShot-style cards.** Captures appear out of the way in a screen corner and stay ready until you act on them.
2. **Hotkey-first.** Every action is a CLI subcommand; nothing requires menus or a settings dialog.
3. **Never lose a capture.** Unsaved captures are deleted only when you close them, run `znip clear`, configure a timeout, or complete an action with `close_after_use` enabled.
4. **Stay focused.** Tasks handled well by the compositor or standard tools (hotkeys, clipboard history, full image editing) stay outside znip.

## Commands

```
znip screen [--output NAME]    capture the focused monitor, or the named output
znip window [--pick]           capture the focused window, or click a window to capture
znip region                    select and capture a region on a frozen screen
znip select                    click a window or drag a region on a frozen screen
znip record [--now]            click a window or drag a region to record; run again to start, and to stop
znip pause                     pause the recording, or go on with it
znip clear                     close every waiting card, discarding unsaved captures
znip quit                      stop the background daemon (for example after updating)
znip daemon                    run the background daemon directly (started automatically by captures)
znip --help | -h               print usage
znip --version                 print version
```

`screen`, `window`, `region`, `select`, and `record` also accept `--copy` and `--save` to act immediately. When a capture is saved by a command (`--save` or `after_capture.save = true`), its path is printed to stdout.

The `znip record` that started a recording ends with it. Ending that command (such as with `Ctrl+C`) or `znip quit` also stops the recording and keeps it. The `znip record` that stops one succeeds right away, and ignores `--copy` and `--save`. The same goes for one that starts it, while the bar is there. With `--now` there is no bar, and the recording starts at once with the last choices, or after up to 3 seconds if the camera needs that long. The cross on the bar cancels the recording, and until it starts or is cancelled, no other capture can be made. Escape works only while selecting.

### Exit codes

- `0` — succeeded
- `1` — runtime failure
- `2` — invalid arguments or configuration error
- `3` — cancelled by the user

## Configuration

znip reads `$XDG_CONFIG_HOME/znip/config.toml` if `$XDG_CONFIG_HOME` is an absolute path, otherwise `~/.config/znip/config.toml`. The file is optional, every key is optional, and unknown keys are rejected. Configuration is re-read on every capture and applied to open cards as well; a syntax or validation error fails that command without disturbing existing cards.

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

Validation rules:

- `save.directory` must start with `/`, `~/`, or be `~`.
- `save.filename` must be 1–200 bytes, cannot contain `/`, and must be a valid `strftime` format string.
- `recording.directory` follows the rules of `save.directory`, and recordings are named by `save.filename`.
- `recording.fps` must be between `1` and `60`.
- `recording.dim` must be between `0` and `90`.
- `recording.frame` must be between `1` and `8`.
- `cards.max_visible` must be between `1` and `20`.

## What znip does

- **Capture:** full monitors, focused windows (even when occluded by another window), click-to-pick windows, regions on a frozen screen, and combined click-or-drag selection (`select`) with window edge snapping.
- **Recording:** a window or a region to an MP4 file with the mouse pointer, and with the system audio, the microphone and the picture of a camera if wanted, which waits as a card like a screenshot does.
- **Multi-monitor and scaling:** supports multiple outputs, mixed and fractional scale factors, and rotated displays.
- **Cards:** stacked in any screen corner with hover buttons for Copy, Save, Edit, and Close.
- **Clipboard:** serves `image/png` via `ext-data-control-v1` so pasting continues to work after a card closes.
- **Drag and drop:** drags a card directly into other programs as a file URI or raw PNG.
- **Editing:** launches `znip-edit` for cropping, arrows, boxes, outlined text, numbered steps, and solid-black redaction.
- **Persistence:** waiting captures survive a daemon restart or crash (cleared on logout).

Window capture and window picking currently require [zbspwm](https://github.com/scottzach1/zbspwm) on [river](https://codeberg.org/river/river). Support for querying windows on Sway or Hyprland does not exist yet and may be added later.

## Out of scope

| Not planned | Alternative |
|---|---|
| Re-editable layers after Done, freehand drawing, blur tools | Open the saved PNG in GIMP or another editor |
| Streaming, video editing | OBS, or a video editor |
| Scrolling capture, OCR, image uploading | Dedicated tools |
| Global hotkey handling | `sxhkdrc` or your compositor's keybindings |
| Settings GUI or system tray icon | `config.toml` |
| Built-in screenshot library/history | Your screenshots folder |
| Clipboard history | `cliphist` or another clipboard manager |
| Spanning a single region across two monitors | Capture each monitor separately |
| GNOME | Lacks the required capture and layer-shell protocols |
| KDE | Requires KDE-specific capture APIs rather than the shared protocol |
| Packages in distributions (AUR and others) | The Arch package of each [release](https://github.com/scottzach1/znip/releases), or build from source |
| X11 | `flameshot` or similar X11 tools |

## Known limits

- `window --pick` and `select` query window positions once at the start. If windows move, open, or close during selection, cancel and retry.
- Captured windows have no alpha transparency: wlroots 0.20 renders every captured window onto an opaque black background, so rounded corners and translucent areas appear on black.
- On scaled monitors, wlroots 0.20 captures individual windows at scale 1 (lower pixel resolution than on screen). Monitor and region captures keep full physical resolution. In `znip select`, this is the difference between dragging a plain region and snapping to a window (blue outline).
- Monitor and region captures reflect what is on screen without the mouse cursor.
- Clicking a window in `znip select` captures that window live after the click, so its contents may differ slightly from the frozen preview.
- On fractional scales (such as 1.25), cards are rendered at the next integer scale and downscaled by the compositor, making them slightly soft. Cards captured before plugging in a higher-scale monitor are similarly soft. Actual captured PNGs are unaffected.
- `znip window` captures only the toplevel window surface; open popups or menus may not be included.
- Without a supported window manager (`zbspwm`), `znip window` fails and `znip screen` requires `--output` whenever more than one monitor is connected.
- Sandboxed applications (such as Flatpak) may not be able to open a dragged file URI from `$XDG_RUNTIME_DIR`. Applications that accept `image/png` drops still receive the image directly.
- Chrome running under XWayland ignores dragged cards. Native Wayland Chrome and Firefox (under Wayland or XWayland) work.
- The camera is shown on the screen, inside of the region, and is recorded from there, as in a mirror. It is a quarter as wide as the region, from 120 to 400 pixels, and smaller in small regions. One that is less than 64 wide or 48 high has no room for it. It covers what is below it for the mouse too.
- A recording has one sound track with the system audio and the microphone together, from the default devices. Without PulseAudio or `pipewire-pulse`, or if a device is gone, it goes on without that sound and says so.
- A recording is a part of one monitor. The user can move that by its frame, but not make it larger or smaller, or take it to another monitor. It does not follow a window that moves, and shows what covers it. For 10 pixels around the region, the mouse takes the frame and not what is below it. If the monitor changes its size or scale, or is unplugged, the recording ends and is kept. After a change of the scale, its last picture may show the red frame.
- While recording, everything on that monitor outside of the region is darker, and so are screenshots of it. Set `recording.dim` to `0` if you do not want that. Other monitors stay as they are.
- While recording, cards are hidden on that monitor if they could be in the recording.
- The control is below, above or next to the region. If there is no room for it, such as with a single window that fills the screen, run `znip record` again to stop, and `znip pause` to pause.
- `recording.fps` is about the most that a video has. It has fewer frames where nothing changes, which a few video editors do not handle well.
- A video has an even number of pixels in both directions, so up to one row and one column at the edge are left out.
- A recording stops when less than 1 GB is free on the disk.
- If znip crashes while recording, the recording is usually still complete. If the computer does, it is lost.
