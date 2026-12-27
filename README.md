# znip

Screenshots for Wayland that wait in the corner of the screen until you copy or
save them, like CleanShot on macOS. You start it from a hotkey.

## Status

Works, and has just come into daily use. Several monitors, scales and turned
monitors are tested automatically, but not yet on real ones. It is made for
[river](https://codeberg.org/river/river) with
[zbspwm](https://github.com/scottzach1/zbspwm).

## Installing it

You need Rust, river 0.5.2 or later, a current zbspwm, and `notify-send` with a
notification daemon to see errors from a hotkey.

```sh
cargo build --release --locked
install -Dt ~/.local/bin target/release/znip target/release/znip-edit
```

After an update, run `znip quit`, so that the next capture starts the new version.
Waiting cards come back, but a copied picture is gone unless a clipboard manager has it.

## Using it

Start it from your `sxhkdrc`, which zbspwm reads from `~/.config/sxhkd/` unless you
chose another with `--sxhkdrc`. For example:

```sh
# Click a window, or drag over a part of the screen. Going nearly around a window
# snaps to it
super + shift + s
	znip select

# The focused window, or with ctrl the one you click
super + {_,ctrl + }Print
	znip window {_,--pick}

# The whole monitor
Print
	znip screen
```

Then run `bspc wm -r`, which makes zbspwm read it again.

Each capture waits as a card in the bottom left corner. Point at it to copy, save, edit
or close it. A capture that you neither copied nor saved comes back after a restart of
znip, but not after a logout. `znip clear` closes every card and discards the unsaved
ones. Escape or the right mouse button cancels a selection.

Or drag the card into another program, such as a chat, a file manager or a terminal. It
gets a PNG file, and the card closes once that has worked.

The pencil opens a window to draw arrows and boxes, write, number steps, crop, and hide what
others should not see. Done puts the result into the card. Each click with Number places the
next one in a circle. Click one again to count it up, or scroll to change it either way. The
keys are `c`, `a`, `b`, `t`, `n` and `h` for the tools, `1` to `4` for the colours, Ctrl+Z and Ctrl+Enter. To let the window
float, add this to your `bspwmrc`:

```sh
bspc rule -a znip-edit state=floating center=on
```

`--copy` and `--save` do that at once, without a click. [docs/scope.md](docs/scope.md)
has every command.

## Settings

They are in `~/.config/znip/config.toml`, or in `$XDG_CONFIG_HOME/znip/` if you have set
that. You make the file yourself. Without it, or for what it leaves out, these count:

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

A change counts from the next capture on. The folder is made when it is first needed.

## How it works

See [docs/architecture.md](docs/architecture.md), [docs/code-layout.md](docs/code-layout.md)
and [docs/security.md](docs/security.md).

## Licence

BSD-2-Clause. See [LICENSE](LICENSE).
