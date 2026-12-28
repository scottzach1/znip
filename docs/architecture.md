# Architecture

This document explains how znip is structured and why its components work the way they do. See [code-layout.md](code-layout.md) for the file map, core types, and step-by-step capture flow.

## Overview

```
 hotkey -> znip <command> --socket--+              +-- config, file names
                                    |              +-- card stack
 zbspwm (window/monitor queries) ---+-> daemon -> core -- selection & snapping
 pointer/keyboard on overlays ------+    |  ^
                                         v  |
                        capture, overlay, clipboard <--> compositor
                                         |
                                         +-> store (waiting captures, saved files)
```

When a hotkey runs `znip`, the CLI connects to a single background daemon over a Unix socket and waits for a reply. A persistent daemon is required both to display waiting cards and because Wayland requires the clipboard owner to stay alive until data is pasted. Both CLI and daemon live in the `znip` binary; the annotation editor is a separate binary (`znip-edit`).

## Crates

| Crate | Responsibility | Must not contain |
|---|---|---|
| `core` (`znip-core`) | Config parsing, filenames, card state machine, selection and cropping math, window hit-testing and snapping, IPC messages, zbspwm wire protocol | Wayland, sockets, filesystem I/O, child processes, system clock |
| `znip` | CLI, daemon event loop, Wayland capture/overlays/clipboard/drag, zbspwm client, storage | Pure decision logic that can be tested in `core` |
| `edit` (`znip-edit`) | Standalone editor window and drawing engine | Card lifecycle logic (it only writes the edited PNG and notifies the daemon) |
| `png` (`znip-png`) | Shared 8-bit RGB PNG reader/writer with size limits | |

## Design rules

1. **Capture first, draw second.** Pixels are grabbed before znip displays any new surface.
2. **Never block the event loop.** PNG encoding/decoding, file saves, and paste transfers run on worker threads. Window-manager queries have timeouts.
3. **Durable before success.** A capture command reports success only after the PNG is written to the waiting folder.
4. **Isolated window-manager integration.** Only `desktop` talks to `zbspwm`; adding another compositor backend later means extracting a trait there.

## Capturing

znip uses `ext-image-copy-capture-v1` with either an output (`ext-output-image-capture-source-manager-v1`) or a foreign toplevel (`ext-foreign-toplevel-image-capture-source-manager-v1`) as the source. Toplevel capture grabs the window directly, even if another window covers it.

1. Resolve the source: output by name, or window by its `ext-foreign-toplevel-list-v1` identifier.
2. Create a capture session and wait for the compositor's buffer size and supported `wl_shm` formats.
3. Allocate a shared-memory buffer and request a frame.
4. If the source resizes mid-capture (`BufferConstraints`), retry up to 3 times.

`wlr-screencopy` is not used because it cannot capture individual windows, and modern wlroots-based compositors (river, Sway, Hyprland) implement `ext-image-copy-capture-v1`.

**Row stride.** wlroots requires the buffer stride to be a multiple of the pixel size. On GPUs/drivers that advertise 3-byte `BG24` (such as NVIDIA on river), rounding rows up to 4-byte alignment fails on widths not divisible by 4. znip uses `width * bytes_per_pixel` with no row padding, which also matches wlroots' fast single-copy readback path.

Every frame submits `damage_buffer` for the full dimensions before calling `capture`. The frame's `transform` event tells znip how to un-rotate or un-flip pixels from rotated outputs.

**Keeping cards out of captures.** Cards would appear in monitor captures (though not in toplevel window captures). Before requesting an output frame, znip hides its card surfaces by making them transparent over the same Wayland connection. Because wlroots renders a fresh frame for the capture after receiving prior requests on that connection, there is no extra sleep or frame callback needed. (In stress testing on wlroots, with 2,000 captures in headless river and 300 on an RTX 3080, cards never leaked into a capture. Non-wlroots compositors would need to be verified separately.)

## Post-capture pipeline

| Stage | Where |
|---|---|
| Un-rotate, crop, and downscale card thumbnail | Worker thread |
| Show the card immediately (before PNG finishes) | Event loop |
| Compress to 8-bit RGB PNG and write to waiting folder | Worker thread |
| Reply to the CLI command | Event loop |
| Free raw RGB pixels (for example, ~22 MB for a 5120×1440 screen) | After write completes |

Users can click **Copy** or **Save** on a card before its PNG finishes writing; the action queues and runs as soon as the write completes, even if `close_after_use` has already hidden the card. Only **Close** or `znip clear` cancels and discards an in-flight capture (returning success to the waiting command). Once written, only the small card thumbnail remains in memory alongside the compressed PNG on tmpfs.

## Recording

`znip record` uses the same capture protocol with a session that stays open, and asks for the pointer to be painted into the frames. The compositor sends a frame only when something has changed. A worker crops each one and writes it to `ffmpeg` with its time, as an uncompressed Matroska stream (`matroska.rs`), and repeats the last one after a second without changes. So the video has a variable frame rate, as those of macOS do, and a still screen costs nearly nothing.

At most three frames are with the worker. If `ffmpeg` cannot keep up, znip asks for fewer. The video then has fewer frames, but each at the right time, and neither memory nor the time to finish the file grows with the length of the recording.

`ffmpeg` makes H.264 with `libx264` on the processor. A video encoder on the graphics card would be another thing that may be missing or limited in size, and was slower in measurements (a 1080p test ran at 367 frames per second with `libx264 -preset veryfast` and at 301 with NVENC on an RTX 3080).

While a recording is paused, there is no capture session, and a frame that was under way is dropped. Going on opens a new session, whose first frame is always whole and new. So nothing from the pause can be in the video, not even for one frame. The time in the video stands still until that frame is there.

### Sound

Each source has an `ffmpeg` of its own that reads it through the PulseAudio protocol and writes plain samples, which a thread passes to the worker in pieces of 20 ms with the time in the video when they came. `sound.rs` puts pieces of a source one after the other as long as they come at most 180 ms late, as their times are never exact. After a larger gap it starts anew, and if a source is more than 40 ms off for a whole second, it is moved, so that two clocks cannot drift apart. It adds the sources up, and is silent where nothing came. The worker writes the sum as a second track of the same stream, 200 ms behind, so that `ffmpeg` never waits for a source that is silent or gone.

The programs run only from the first frame to the end. During a pause they go on, but what they send is dropped, also in the first 150 ms after it, as that may still be from the pause.

What was chosen on the bar is kept in `$XDG_STATE_HOME/znip/recording.json`.

### Camera

The picture of a camera is a surface above the area, so the compositor puts it into the frames like everything else, and what the user sees is what is recorded. An `ffmpeg` of its own reads the camera with V4L2 and scales it to the exact size of the box. A thread keeps only the newest picture and wakes the event loop, which draws the round corners.

The box is moved with a transparent surface that is as large as the area and never moves itself. Only its input region follows the box when the button is up. With a surface that moves, some compositors tell places from where it is, and others from where it was when the button went down.

### What is not in it

What is around a recording cannot be in it, as it is a part of a monitor and not of a window:

- The red frame, the control and what makes the rest of the monitor darker are outside of the area. The control goes below, above or next to it, and is left out if there is no room.
- The user can move the area by its frame. Every frame of the capture has the whole monitor, and the part for the video is cut out of it. While a frame is under way, nobody can tell whether it shows the monitor before or after a move, so the area moves only between two of them. A test records while it is dragged, and looks for the frame in the video.
- Cards on that monitor are hidden if the area overlaps the strip where they are.
- The selection, and later the bar, are taken off the screen before the first frame is requested.

A window is recorded as the part of the monitor that it covered at the start. Capturing the window itself would follow it, but without its menus and, under wlroots 0.20, at scale 1.

Recordings can be larger than the memory behind `$XDG_RUNTIME_DIR`, so they wait on disk in `$XDG_STATE_HOME/znip/recordings-$WAYLAND_DISPLAY/` (`~/.local/state` by default) as `{id}.mp4`, with a small `{id}.png` for the card and the same `{id}.json`. These two are written with the first frame. `ffmpeg` ends when its input does, also if znip crashes, and holds a lock on the file until then. So the next daemon waits for it before it shows the card. A file without an index is logged and left until `znip clear`. Copying and dragging a recording offer a hard link in a `dragged/` folder there, as copying a large file would take too long at that moment. The limits for dragged files below apply, but the newest one is kept whatever its size.

## Overlays

**Cards.** Each monitor with visible cards gets one `wlr-layer-shell` surface on the `overlay` layer, anchored full height along the configured edge so adding or removing cards never resizes the surface. Its Wayland input region covers only the card rectangles so clicks outside pass straight through, and keyboard interactivity is disabled. When more cards exist than `max_visible`, stacked edges peek out behind the oldest visible card.

**Selection (`region`, `window --pick`, `select`).** Every active monitor gets an `overlay` layer surface with `exclusive_zone = -1` (covering status bars) and exclusive keyboard focus. Outputs that fail to capture (for instance, sleeping displays) are omitted.

- For `region` and `select`, each surface displays the captured shared-memory buffer directly with its original `wl_output` transform (avoiding a full-screen pixel copy) and maps it to logical surface size via `wp_viewporter`, so selection matches pixels accurately even at fractional scales like 1.25.
- Dimming outside the selection and the selection outline are rendered as eight `wl_subsurface` patches backed by `wp_single_pixel_buffer_v1` stretched via `wp_viewporter`. Moving the mouse updates only subsurface coordinates and sizes, avoiding full-screen redraws even on ultrawide displays.
- For `window --pick`, surfaces are transparent over the live desktop and highlight the uncovered portions of the window under the cursor.
- For `record`, surfaces are transparent over the live desktop, and otherwise behave as for `select`.
- For `select`, znip queries `zbspwm` for window placements before freezing the screen (with a 0.3 s timeout; if it times out or fails, region dragging still works). Hovering highlights the window under the pointer; clicking (a movement box smaller than 10 logical pixels) captures that window live. Dragging selects a region unless all four edges land within 20 logical pixels (or 1/8 of a small window's side) of a non-occluded window, in which case the border turns blue and releasing captures that window live.
- Escape (checked by raw evdev keycode `1` to avoid linking `libxkbcommon`) or right-click cancels. Mouse buttons act on release so the underlying window never receives stray release events.
- Card surfaces are hidden during selection because `wlr-layer-shell` does not guarantee stacking order between surfaces on the same layer.

Overlays use `smithay-client-toolkit` for Wayland plumbing and `tiny-skia` for card/icon rendering. Card buttons use icons only, so the daemon needs no font stack or GUI toolkit.

## Window manager integration

Wayland does not expose which window has focus in a way that maps directly to `ext-foreign-toplevel-list-v1`, nor does it report window geometry or stacking order. znip queries `zbspwm` over its Unix socket using the bspwm NUL-separated wire protocol (without invoking `bspc`):

| Query | Purpose |
|---|---|
| `query -T -n focused` | Returns `client.identifier` (matching `ext-foreign-toplevel-list-v1`) and `className` (`app_id`). Fails cleanly if focus is on a split or empty node |
| `query -T -m focused` | Returns the focused monitor's logical rectangle, matched against Wayland outputs via `xdg-output` logical position (works even if outputs are renamed) |
| `query --placements` | Returns visible windows in bottom-to-top stacking order with exact geometry and border widths, used by `--pick` and `select` (added in zbspwm [scottzach1/zbspwm#73](https://github.com/scottzach1/zbspwm/issues/73)) |

znip connects to `$XDG_RUNTIME_DIR/zbspwm-$WAYLAND_DISPLAY.sock` first and falls back to `$BSPWM_SOCKET` only if no listener is present there (preventing nested sessions from accidentally querying an outer session).

Window-manager backends for Sway and Hyprland do not exist yet; if added later, `desktop` will dispatch behind a trait.

## Daemon lifecycle

The daemon listens on `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY.sock`, isolating nested Wayland sessions automatically. IPC messages are newline-delimited JSON.

- **Startup:** If no daemon is listening, a CLI command spawns `znip daemon` (with stderr redirected to `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY.log`) and retries connecting for up to 2 seconds. A non-blocking `flock` on `znip-$WAYLAND_DISPLAY.lock` guarantees only one daemon runs per display. If two commands race to start daemons, the second exits cleanly and both commands talk to the first. Once locked, the daemon truncates its log; the log is capped at 256 KiB and suppresses consecutive duplicate messages. If startup fails, the CLI surfaces the last non-empty log line.
- **Shutdown:** Triggered by `znip quit` or loss of the Wayland compositor. Active or queued capture jobs are cancelled with an error reply, while any in-progress waiting-folder PNG writes and pending file saves finish first. The daemon unlinks its socket before releasing the flock so it can never unlink a successor's socket, then replies to `znip quit` so a new daemon can start immediately. `znip quit` succeeds without spawning a daemon if none is running.
- **Accept errors:** If `accept()` fails (for example, temporary file descriptor exhaustion), the listener pauses for 1 second before retrying rather than spinning.
- **Version mismatch:** Every reply includes the daemon's package version. If it differs from the CLI's version, the command still succeeds but warns the user to run `znip quit`.
- **Limits & notifications:** Up to 32 clients may send requests concurrently, each with a 2-second read timeout. Replies fit within the socket buffer and write without blocking. A capture requested while selection is active fails immediately. When a command fails outside a foreground terminal (such as from a hotkey), it also notifies the user via `notify-send` if installed.

## Waiting captures and saving

Waiting captures are stored in `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY/` as `{id}.png` and `{id}.json` (containing app ID, timestamp with timezone, and output name). Because `$XDG_RUNTIME_DIR` is tmpfs, writes are fast and automatically cleared on logout. On startup, the daemon restores existing `.png` captures as cards and cleans up orphaned `.part`, `.json`, and `.edit` files. Corrupted PNGs are logged and left until `znip clear`.

PNG files are written to `{id}.part` and atomically renamed to `{id}.png` on completion. Total waiting-folder storage is capped at a fixed 500 MB (`500_000_000` bytes) so captures cannot fill `$XDG_RUNTIME_DIR`; once reached, new captures are refused rather than silently deleting older ones.

Saving copies the PNG from tmpfs to the configured destination directory (usually on another filesystem). Files are created with `O_CREAT | O_EXCL` (`create_new`) and mode `0600` so an existing file is never overwritten, appending `-2`, `-3`, and so on (up to 10,000) if a name is already taken. If the copy fails, the partial destination file is deleted while the waiting capture remains intact.

## Clipboard

znip uses `ext-data-control-v1` directly (as `smithay-client-toolkit` does not wrap it) to set clipboard ownership without window focus. For a recording it offers the address of the file (`text/uri-list` and `x-special/gnome-copied-files`), as programs do not take a video itself. For a screenshot it offers `image/png` backed by an open `Arc<File>` handle, so pasting keeps working even after the card closes and its waiting file is unlinked, until something else is copied or the daemon exits.

Each paste transfer runs on a dedicated thread using non-blocking writes and `poll`, giving up if a reader stalls for 5 seconds or takes longer than 60 seconds total. Concurrency is capped at 16 simultaneous pastes and 100 new pastes per second. Each copy creates a fresh data source, as required by the protocol.

## Drag and drop

Dragging uses standard `wl_data_device` (version 3, required for `dnd_finished` notifications). A drag begins once the pointer moves at least 8 logical pixels with the left button held and leaves the button it started on; until then it counts as a click. While dragging, a card can only be closed and will not time out. A scaled thumbnail follows the cursor.

| Offered MIME type | Payload |
|---|---|
| `text/uri-list` | `file://` URI to a named PNG copy (preferred by most apps) |
| `image/png`, or `video/mp4` for a recording | The bytes of the file, served via the same rate-limited transfer worker as clipboard pastes |

The dragged file is copied into `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY/dragged/{id}/{filename}.png` so target apps can read or modify it even after the card closes. Up to the 10 most recent dragged files are retained, bounded by 100 MB total (in addition to the 500 MB waiting cap; the newest drag is always kept). Copying happens synchronously in memory before `start_drag` because the drop can occur immediately. If no target accepts the drop, the temporary copy is deleted immediately. When the target sends `dnd_finished`, the card closes if `close_after_use` is enabled.

## Editor (`znip-edit`)

`znip-edit CAPTURE RESULT [SOCKET]` is a separate process so `eframe`/`egui`, OpenGL state, and font data stay out of the resident daemon and an editor crash cannot lose captures. It never modifies `CAPTURE`. On **Done**, it writes to `{RESULT}.{pid}.part`, renames it to `RESULT`, and exits `0`. Closing without saving exits `3` and leaves no output file; closing while writing waits for the write thread to finish and counts as **Done**. Only 8-bit RGB PNGs within the 256 MiB limit are accepted.

When opened from a card's pencil button, the daemon launches `znip-edit` with the waiting PNG, `{id}.edit` as `RESULT`, and the daemon socket path. While open, the card allows only **Close** and pauses its timeout:

1. A worker waits for `znip-edit` to exit (capturing stderr only to report failures).
2. If `{id}.edit` exists, a worker validates and decodes it to build a new thumbnail.
3. The daemon renames `{id}.edit` over `{id}.png` and updates the card.

Closing the card while editing sends a byte on `znip-edit`'s stdin to tell it to exit and discards the capture. If the daemon itself exits, stdin closes without that byte and the editor stays open; on **Done**, it notifies the socket (or the next daemon picks up `{id}.edit` on startup). Card IDs are initialized from microsecond timestamps so a stale `.edit` file can never collide with a new card.

Edits are stored as an ordered list in original image coordinates. Crops are entries in the same list, so prior annotations keep their coordinates and crops can be undone. Both live preview and final export render through the same `tiny-skia` drawing functions (`paint.rs`). Static finished edits are cached in a scaled pixmap so active strokes redraw only the current shape.

**Hide** fills solid black aligned to whole pixels (blurring is avoided because blurred text can sometimes be recovered). **Text** renders single-line text with a contrasting outline using bundled **Liberation Sans Bold** (SIL Open Font License 1.1), read via `skrifa`.

## Dependencies

| Crate | Purpose |
|---|---|
| `wayland-client`, `wayland-protocols`, `smithay-client-toolkit` | Wayland client protocol and layer-shell/seat/output handling |
| `calloop`, `calloop-wayland-source` | Single-threaded daemon event loop (shared with `smithay-client-toolkit`) |
| `wayland-backend` | Enabled with the `log` feature so broken connections do not call `eprintln!` and panic |
| `tiny-skia` | 2D software rendering for cards, icons, and editor annotations |
| `png` | PNG encoding and decoding |
| `eframe` | Editor window and `egui` UI (`znip-edit` only) |
| `skrifa` | Font glyph outline extraction (`znip-edit` only) |
| `toml`, `serde`, `serde_json` | Configuration and IPC/metadata serialization |
| `jiff` | Timestamps and `strftime` formatting |
| `rustix` | File locking (`flock`), non-blocking pipe I/O and `poll`, `RLIMIT_NOFILE`, UID checks, and foreground terminal detection (`znip` and `znip-edit`) |

There is no async runtime; thumbnail downscaling is a small box-averaging routine in `znip-core`.

## Testing

| Layer | Scope | Where it runs |
|---|---|---|
| Unit tests | `znip-core`, `znip-png`, `znip-edit`, and `znip` logic: config, filename sanitization, card state machine, cropping, row strides (including 3-byte formats not offered by headless Sway), malformed inputs | `cargo test` / CI `tests` workflow |
| Headless Sway session tests | End-to-end daemon, capture, cards, clipboard, drag, and editor tests in isolated headless Sway 1.12 instances with known-colour test windows and a stub `zbspwm` | `dev/check.sh` (when `sway`, `grim`, `wl-clipboard`, and `ffmpeg` are installed) and CI `tests` workflow |
| Real-session checks | river + real `zbspwm`, NVIDIA GPU, physical display refresh/sleep, XWayland apps | Local manual testing |

## Benchmarks and hardware notes

Measured on river 0.5.2 (wlroots 0.20.3) with an NVIDIA RTX 3080 and a 5120×1440 monitor:

- Full 5120×1440 monitor capture (including hiding card surfaces): ~24 ms.
- For comparison, `grim` with its fastest PNG compression (`-l 1`) adds ~125 ms. znip compresses off the event loop.
- Recording 4954×1360 in headless Sway on that GPU, with 24 processor threads: at 30 frames per second 15% of a core for znip and 173% for `ffmpeg`, at 60 frames 35% and 364%. The file was ready about 0.1 s after the end.
- Unpadded `width * 3` row stride captures arbitrary window widths (tested on 1055, 1271, and 3830 px widths) where 4-byte padded strides fail under wlroots.

## Technical risks

| Risk | Mitigation |
|---|---|
| wlroots updates cause cards to appear in monitor captures | Covered by headless Sway session tests |
| NVIDIA driver or compositor regressions | Checked in local real-session runs |
| `ext-image-copy-capture-v1` is a staging protocol | Confined to `capture.rs` |
| `zbspwm` wire format changes | Isolated to `bspwm.rs` and `desktop.rs`; tested against real `zbspwm` locally |
| High memory usage when freezing ultrawide monitors | Buffers live only during active selection (~22 MB for 5120×1440 at 3 Bpp) and at most 3 PNG compressions run concurrently |
