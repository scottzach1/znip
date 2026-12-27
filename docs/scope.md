# Scope

**Status:** agreed. The decisions behind it are at the end.

## Goal

Take a screenshot with a hotkey, and have it wait in the bottom left corner until
it is copied, saved or closed, as CleanShot does on macOS. Built first for one
user's daily setup: river with zbspwm. Success means using znip instead of grim,
slurp and swappy for a normal work week, without missing anything.

## Principles

1. **CleanShot is the reference** for how the cards feel.
2. **Quick from a hotkey.** Every feature is a command. Nothing needs a menu.
3. **Never lose a capture.** znip deletes an unsaved one only when the user closes
   it, clears it or sets a timeout.
4. **Use what exists.** If the compositor or a small standard tool does a job,
   znip does not.

## Commands

```
znip screen [--output NAME]    the focused monitor, or the one named
znip window [--pick]           the focused window, or the one clicked
znip region                    a part of the screen, selected on a frozen picture
znip select                    the window you click, or the part you drag over
znip clear                     close every card, unsaved ones too
znip quit                      end the background process, for example after an update
znip daemon                    the background process, which captures start
```

`screen`, `window`, `region` and `select` also take `--copy` and `--save`, to do that at once.

Exit codes: 0 done, 1 failed, 2 wrong usage or config, 3 cancelled by the user.

## Config

`~/.config/znip/config.toml`. Every setting is optional, and an unknown one is an
error. It is read again for each capture, and then counts for the open cards too. A
mistake in it makes that command fail and leaves the cards as they are.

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
```

## In scope

| Area | What | Milestone |
|---|---|---|
| Capture | The focused monitor, and the focused window even if something covers it | M1 |
| Saving | Folder and file name from the config. Until there are cards, every capture is saved | M1 |
| Cards | Stacked in a corner, with Copy, Save and Close | M2 |
| Clipboard | Pasting works after the card is gone | M2 |
| Restart | Unsaved captures survive a restart or crash of znip, but not a logout | M2 |
| Region | Select on a frozen screen | M3 |
| Picking | Click a window to capture it. Needs an addition to zbspwm | M3 |
| Monitors | Several, at different and fractional scales | M3 |
| Editing | Crop, arrows, boxes, text and hiding, in a window that the card opens | M4 |
| Dragging | Drag a card into a program | M4 |
| Compositors | Sway and Hyprland | M4 |

## Out of scope

| Not doing | Instead |
|---|---|
| Changing an edit after Done, layers, freehand drawing, blurring | Open a saved file in GIMP |
| Recording, scrolling capture, reading text, uploading | Not planned |
| Handling hotkeys | `sxhkdrc`, or whatever starts commands |
| A settings window or tray icon | The config file |
| A history of captures | The folder they are saved in |
| Clipboard history | cliphist |
| A region across two monitors | Capture each |
| GNOME | It has neither the capture nor the overlay protocols |
| KDE | It needs its own capture code. KDE declined the shared protocol for that |
| X11 | flameshot |
| Packaging | Not for now |

## Known limits

- `--pick` and `select` ask for the windows once. If they move, open or close meanwhile, cancel and
  pick again.
- A window has no transparency, so rounded corners and see-through parts are on black.
  wlroots 0.20 draws every captured window on an opaque background.
- On a monitor with a scale, wlroots 0.20 captures a window at scale 1, so with fewer
  pixels than on screen. Regions and monitors have all of theirs. With `select`, that is
  the difference between a region and a drag that turns blue.
- A region or monitor shows what is on screen, without the pointer.
- A window that is clicked with `select` is captured then, so it can look different from
  the frozen screen.
- With a scale such as 1.25, cards are drawn at the next whole one and the compositor
  makes them smaller, so they are slightly soft. The same goes for cards from before a monitor with
  a larger scale was plugged in. Captures are not affected.
- `znip window` captures only the window itself. Menus that are open may be missing.
- Without a window manager that znip can ask, `window` fails and `screen` needs
  `--output`, unless there is only one monitor.
- Programs in a sandbox such as Flatpak may not be able to read a dragged file. If they
  take pictures, that still works.
- Chrome gets nothing from a drag if it runs under XWayland. As a Wayland program it does,
  and so does Firefox either way.

## Decisions

Agreed on 2026-12-27 in #1.

1. **Compositors:** river first, then Sway and Hyprland. No GNOME or KDE.
2. **`znip window` takes the focused window,** because that is the quickest from a
   hotkey. `--pick` is for clicking on one.
3. **Captures wait** until the user acts. Copying or saving at once is a setting.
4. **A card closes after Copy or Save,** which a setting changes.
5. **Dragging waits until M4.** It is a big part of CleanShot, so it can move to M2.
6. **Audience:** personal for now, as for zbspwm.
