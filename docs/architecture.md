# Architecture

**Status:** agreed in [#1](https://github.com/scottzach1/znip/issues/1). This describes znip as it is.

## Shape

```
 hotkey -> znip window --socket--+              +-- config, file names
                                 |              +-- card stack
 zbspwm (which window?) ---------+-> daemon -> core -- selection
 pointer on a card --------------+    |  ^
                                      v  |
                     capture, overlay, clipboard <--> compositor
                                      |
                                      +-> store (waiting captures, saved files)
```

The command that a hotkey starts sends a request to a background process and waits for
the result. That process has to stay, because it draws the cards, and on Wayland the
program that copied something must be there when it is pasted. Both are the same program.
The editor is another one.

## Crates

| Crate | Contains | Must not contain |
|---|---|---|
| `core` | Config, file names, the card stack, selection and cropping, which window is meant, messages, zbspwm's replies | Wayland, sockets, files, processes, the clock |
| `znip` | Everything below but the editor, in one program | Decisions that could be tested in `core` |
| `edit` | `znip-edit`, the window to edit a capture | What happens to the card. It only tells the daemon which one is done |
| `png` | Reading and writing the PNG files of both | |

[Code layout](code-layout.md) has the files, types and steps.

## Rules

1. **Capture first, then draw.** The pixels are read before znip shows anything new.
2. **Never block the event loop.** Compressing, writing files and answering a paste
   happen on worker threads. Asking the window manager has a time limit.
3. **A capture is on disk before the command reports success.** Until then a crash
   could lose it.
4. **One way to ask about windows.** Only `desktop` knows which window manager runs. It
   becomes a trait when there is a second one.

## Capturing

znip uses `ext-image-copy-capture-v1`, with a monitor or a window as its source. A
window is captured by itself, so it does not matter what covers it.

1. Find the source: the monitor by name, or the window by its identifier in
   `ext-foreign-toplevel-list-v1`.
2. Start a session. The compositor names the size and the pixel formats.
3. Make a buffer in shared memory and ask for a frame.
4. If the size changed meanwhile, start again, at most three times.

The older `wlr-screencopy` is not used, as it cannot capture windows, and river, Sway
and Hyprland all have the newer protocol.

**Row size.** wlroots needs the bytes per row to be a multiple of the bytes per
pixel. On the RTX 3080 river offers only `BG24`, with 3 bytes. Rounding a row up to a
multiple of 4, as grim 1.5.0 does, fails for many widths. znip uses exactly width
times bytes per pixel. That is also the only size that wlroots reads from the GPU at
once, and not row by row.

Each frame needs `damage_buffer` for the whole buffer before `capture`. The frame's
`transform` says how a rotated monitor has to be turned.

**Staying out of the picture.** Cards would appear in a capture of the monitor, but
not in one of a window. So znip first makes its surfaces fully transparent, and asks for
the frame over the same connection. wlroots draws a new frame for a capture, and the
change has arrived by then, so there is no need to wait for it to be on screen. In [#8](https://github.com/scottzach1/znip/issues/8),
2,000 captures in headless river and 300 on the RTX 3080 never had the surface in them.
A compositor that does not use wlroots has to be checked again.

## After a capture

| Step | Where |
|---|---|
| Crop, and scale down for the card | Worker |
| Show the card | Event loop, before the PNG is ready |
| Compress to PNG, write it to the waiting folder | Worker |
| Tell the command that it is done | Event loop |
| Free the raw pixels, 22 MB for the 5120×1440 monitor | |

Copy and Save can be clicked before the PNG is ready, and happen once it is, even if
the card is already gone because of `close_after_use`. Only Close and `znip clear` make
znip drop the result, which counts as success.
Only the thumbnail and the compressed file remain.

## Overlay

Cards are one `wlr-layer-shell` surface for each monitor that has any, on the
`overlay` layer. It is as high as the monitor, so that it does not change its size with
every card. Its input region covers only the cards, so clicks beside them reach
the window below. It never takes the keyboard. If more cards wait than are visible, the
oldest one has edges of others behind it.

The selection screen is a surface on every monitor that shows its frozen picture. Its
exclusive zone is -1, so that it also covers bars. `wp_viewporter` maps the picture's
pixels to the size of the surface, so that what is selected is what is captured, also at
a scale such as 1.25. A monitor that cannot be captured, because it sleeps, is left out.

The buffer of the capture is what is shown, with its own `transform`, so nothing is
copied. The darker surroundings and the border are subsurfaces above it, each a single
pixel (`wp_single_pixel_buffer_v1`) that the compositor stretches, as zbspwm does for its
colours. So moving the pointer does not redraw 5120×1440 pixels.

Escape or the right button cancels. znip only has a keyboard while something is
selected. It looks for the key by its number, because finding out what the layout calls
Escape would need libxkbcommon. If the layout moves Escape elsewhere, the key at the usual
place still cancels.

`znip window --pick` uses the same surfaces, but transparent ones above the live screen.
The window below the pointer gets lighter and a border, and is captured by itself after
the click.

`znip select` freezes like a region, but asks zbspwm for the windows first. The one below
the pointer stays bright, and a click captures it by itself. A drag selects a region,
unless all four edges are within 20 pixels of a window's, or an eighth of a small one's.
Then it means that window, and the line turns blue before the user lets go. The window is
captured after the click and not from the frozen picture, so all of it is there even if
another one covers it, but a drag never means one that is hidden. If zbspwm does not
answer within 0.3 seconds, only dragging works. Moving less than 10 pixels while the
button is down is still a click.

The cards are hidden for all of them, because layer-shell does not say which of two
surfaces on one layer is on top. Buttons count when they go up, or the window below would
get that.

smithay-client-toolkit handles the surfaces, pointer and keyboard, and tiny-skia
draws. Buttons have icons and no text, so no fonts are needed. GTK4 would save work
at first, but is a lot of program for a few pictures with buttons.

## Desktop

Wayland does not tell programs which window has the focus in a way that names it for
capturing, or where windows are. The window manager knows.

| From zbspwm | Used for |
|---|---|
| `query -T -n focused` | `client.identifier`, the same as in `ext-foreign-toplevel-list-v1`, and the app id. There is no `client` if a split has the focus, which is an error |
| `query -T -m focused` | The rectangle of the focused monitor. Its place says which Wayland output it is, by `xdg-output`, because the user can change its name |
| `query --placements` | The windows on screen from the bottom to the top, and where they are, for `--pick` and `select`. Not in bspwm, and in zbspwm since [#73](https://github.com/scottzach1/zbspwm/issues/73) there |

`query -T` has the layout, but not which window covers another, which tab is on top, or
where a floating or centered window really is, which is why zbspwm has `--placements`.

znip speaks bspwm's format to the path that zbspwm makes from `$WAYLAND_DISPLAY`, or
else to `$BSPWM_SOCKET`, which can be the outer session's in a nested one. It does not
need `bspc`.

Sway and Hyprland get their own implementation in M4.

## Daemon

The socket is `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY.sock`, so a nested session has
its own. Requests and replies are one line of JSON.

- **Start:** a command that finds no daemon starts one, and tries to connect for up to
  two seconds. A lock file makes sure that only one runs. If two commands start one
  each, the second daemon exits and both commands reach the first. If that one was just
  ending, the command starts another. What a daemon says on its way down goes to a log
  file beside the socket, and the command shows the last line of it. That file has at most
  256 KiB, and an error that repeats itself is in it once.
- **End:** it exits after `znip quit` or when the compositor does. It finishes writing
  waiting captures and saved files first, and removes the socket before it lets go of
  the lock, so that it never removes the socket of the next one. `znip quit` returns
  after that, so that the next command can start a new daemon at once. It does not start
  one itself, and succeeds if there is none.
- **Trouble:** if it cannot accept a command, for example because too many files are open,
  it tries again after a second.
- **Update:** replies have the version of the daemon. If it is not the same, the command
  works but says to run `znip quit`.

A command has two seconds to send its request, and at most 32 may be doing that. A reply always fits into the socket's
buffer, so writing it does not wait. Waiting for the user has no limit. A second capture during a selection fails with a message.

When a command fails that was not typed into a terminal, it also shows the reason with
`notify-send`, if that is installed.

## Waiting captures

Each one is a PNG and a small JSON file with the app id, time and monitor, in
`$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY/`. This is memory and not the disk, so it is
quick and leaves nothing behind after logging out. On start the daemon shows cards for
those that it finds, and removes unfinished files. A picture that it cannot read stays
until `znip clear`.

Files are written under a temporary name and renamed. They may take up 500 MB, because
other programs need that folder too, and it is a tenth of the memory at most. Beyond
that a new capture is refused before it starts, and nothing older is removed.

Saving copies the file, since `~/Pictures` is on another file system. The new file gets
its final name at once, which fails if the name is taken, and is removed again if the
copy fails. The waiting one stays until the copy is complete.

## Clipboard

`ext-data-control-v1` lets znip copy without having the focus. It offers `image/png`.
The capture stays in memory until something else is copied, even if its card is gone.
After a restart of the daemon the clipboard is empty, unless a clipboard manager such as
cliphist has it.

A worker writes to each program that pastes, and gives up if one stops reading for five
seconds or takes over a minute. At most 16 are served at once and 100 in a second, and others get nothing
meanwhile, because nobody can tell who asks. Copying happens once the PNG is ready, a moment after the click, so nobody has
to wait for it, and what was copied before stays if it fails. Each copy makes a new
source, because the protocol does not let one be used twice. smithay-client-toolkit does
not cover this protocol, so znip uses it directly.

## Dragging

`wl_data_device` drags a card, as any Wayland program does. It begins when the pointer has
moved 8 pixels with the button down, and has left the button that it was on. Until then it
is a click. Meanwhile the card can only be closed, and does not time out. A smaller picture
follows the pointer.

| Type | What the program gets |
|---|---|
| `text/uri-list` | The address of a PNG file. Most programs take this |
| `image/png` | The picture, as when it pastes |

The file is a copy with the name that Save would give it, in `dragged/{number}/` in the
waiting folder. A copy, because programs often open it long after the drop, when the card
is gone, and may even change it. The last ten stay, or fewer if they have over 100 MB
together, which is on top of the 500 MB for waiting captures. The event loop makes the copy
itself, as that takes milliseconds in memory and the button may go up at any time. If nobody takes the card, its file is
deleted at once.

After the program says that it has finished, the card closes, if `close_after_use` is set.
If it takes nothing, the card stays. This needs version 3 of the protocol, as before that
nobody says how a drop ended.

## Editor

`znip-edit CAPTURE RESULT` is a program of its own, so that its toolkit, a font and the
memory for a window stay out of the daemon, and a crash of it costs no capture. It never
writes to the capture. After Done it writes the result under an unfinished name, renames
it, and ends with 0. If the window is closed it ends with 3 and leaves nothing. Closing
it while it writes comes too late, and counts as Done. It only opens PNG files as znip
writes them.

**From a card.** The pencil makes the daemon start it, with the waiting capture, the name
`{id}.edit` next to it, and the daemon's socket. Meanwhile the card can only be closed, so
nothing is copied or saved while the picture is replaced, and it does not time out.

1. The daemon waits for the editor to end, and looks whether there is a result.
2. A worker reads it, with the same limits as captures after a restart. The card stays
   as it was during editing until then.
3. The daemon renames it over the capture and shows it in the card.

Closing the card discards the capture, and a byte on the editor's input tells that to
close. What it says on stderr goes to the daemon, and is only shown if it fails. After
Done the edits are part of the picture.

If the daemon ends, the editor goes on. After Done it says over the socket that there is a
result, or the next daemon finds it when it starts. That daemon does not know which cards
are being edited: they have all buttons, time out, and do not close their editor. A second
editor for one of them does no harm, and the last Done counts. A result without its
capture is deleted. Card numbers begin with the time, so that it is never taken for the
result of a new one.

What the user does becomes a list of edits, in pixels of the capture. Undo takes the last one
away. A crop is one of them, and the others keep their places after it.

The window and the result are drawn by the same code with `tiny-skia`, at different sizes,
so what is shown is what is kept. egui only shows that picture, and the buttons. The
capture is made smaller once for the window, and so is what is finished. While the user
draws, only the newest edit is drawn again, which takes under 10 ms on a 5120×1440 monitor.

Hide draws a black block on whole pixels, because blurred text can sometimes be read again.
Text is one line and has an outline in a contrasting colour. Liberation Sans is in the
program, under the SIL Open Font License.

## Dependencies

| Crate | For |
|---|---|
| `wayland-client`, `wayland-protocols`, `smithay-client-toolkit` | Wayland |
| `calloop`, `calloop-wayland-source` | The event loop, which smithay-client-toolkit uses too |
| `wayland-backend` | Only so that a connection that breaks is not reported with `eprintln!`, which can panic |
| `tiny-skia` | Drawing |
| `png` | PNG |
| `eframe` | The window of the editor, with egui. Only in `znip-edit` |
| `skrifa` | The outlines of letters. Only in `znip-edit` |
| `toml`, `serde`, `serde_json` | Config and messages |
| `jiff` | The time in file names |
| `rustix` | The lock, pipes, and limits of the system |

No async runtime. Scaling down for a card is a few lines of our own.

## Testing

| Level | What | When |
|---|---|---|
| Unit | `core`: file names, config, stack, cropping, damaged messages, and row sizes, as headless Sway only offers 4 bytes per pixel | Every change |
| Headless | Real Sway 1.12 and windows of known colours, compared pixel by pixel. A stand-in answers for zbspwm | Every change |
| river | The same with river and the real zbspwm | Locally, as zbspwm is private |
| Fuzz | Config, app ids, messages, waiting captures | Once, in the review before daily use |
| Real session | NVIDIA, the screen's real speed, monitor sleep, XWayland | Every milestone |

## Verified

Checked on 2026-12-27 on the RTX 3080 with river 0.5.2 and wlroots 0.20.3.

| Fact | How |
|---|---|
| river offers every protocol named here | Listed the globals of the running session |
| Windows can be captured, also hidden ones | grim 1.5.0 with `-T`, on three of six windows |
| The other three failed from grim's row size | Compared the traffic with the source of wlroots and grim. With rows of width × 3, windows 1055, 1271 and 3830 pixels wide work |
| A capture of the 5120×1440 monitor takes 24 ms | The program from [#8](https://github.com/scottzach1/znip/issues/8), with hiding a surface |
| PNG adds about 125 ms with the fastest compression in grim | The same, with `-l 1` |
| zbspwm's identifier is the one for capturing | Compared both lists |

## Risks

| Risk | Response |
|---|---|
| Cards appear in captures after an update of wlroots | The headless test looks for them |
| Trouble with NVIDIA after an update | Real session test |
| The capture protocol is still in staging and could change | Only `capture` uses it. Changes that break it get a new name |
| zbspwm changes its replies | The river test uses the real one |
| Frozen pictures of large monitors need a lot of memory | They exist only while selecting. River uses 3 bytes for a pixel, so 5120×1440 needs 22 MB |
