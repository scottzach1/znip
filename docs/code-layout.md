# Code layout

**Status:** agreed in #1. [Architecture](architecture.md) says what the parts do and why.
This says where the code goes, what passes between the parts, and the order of work.

## Files

```
crates/core/src/          no Wayland, sockets, files, processes or clock
  config.rs               Config, and reading it from TOML
  name.rs                 the file name for an app id and a time
  geometry.rs             Point, Size, Rect, and logical to buffer pixels
  picture.rs              Picture: from a frame, turn, crop, thumbnail
  message.rs              Request and Reply, one line of JSON each
  cards.rs                Cards: which exist, their states, places and buttons,
                          and on which monitors they may be seen
  selection.rs            Selection: from pointer events to a rectangle
  bspwm.rs                questions for zbspwm, and reading its answers
  waiting.rs              what is kept about a waiting capture, and the 500 MB

crates/znip/src/
  main.rs                 picks the command or the daemon
  cli.rs                  arguments, exit codes
  client.rs               reaching or starting the daemon, the editor, notify-send
  daemon.rs               App, the event loop, and doing what the cards decide
  jobs.rs                 the steps from a command to a card
  socket.rs               lock, listener, reading requests, sending replies
  wayland.rs              globals, monitors, and the traits of the toolkit
  capture.rs              frames of monitors or a window
  card_view.rs            the surface with the cards
  select_view.rs          the surfaces for selecting and picking
  draw.rs                 icons, buttons, rounded pictures
  clipboard.rs            sources, and answering programs that paste
  drag.rs                 dragging a card into another program
  desktop.rs              asks zbspwm, on a worker
  log.rs                  errors, limited so that they cannot fill the memory
  store.rs                config, waiting captures and saved files
  work.rs                 worker threads, and their way back to the event loop

crates/edit/src/
  main.rs                 arguments and exit codes of znip-edit
  daemon.rs               telling the daemon, and hearing when to close
  edits.rs                Edits: from pointer and keys to a list of what was done
  paint.rs                drawing that list, for the window and for the file
  window.rs               the window, with egui

crates/png/src/           PNG files, for the daemon and the editor

crates/znip/tests/session/  runs znip in a headless Sway, with a stand-in for zbspwm
crates/znip/examples/     helpers for that: a window with known colours, a mouse, and a
                          program that pastes without end
```

## Types that hold it together

```rust
// core::message
enum Request { Capture(Capture), Clear, Edited(CardId), Quit }
struct Capture { target: Target, copy: bool, save: bool }
enum Target { Screen { output: Option<String> }, Window, Pick, Region, Select }
struct Reply { version: String, result: Result<Done, Failure> }
enum Failure { Failed(String), Config(String), Cancelled }   // exit codes 1, 2, 3

// core::picture. Always the right way up, 3 bytes per pixel.
struct Picture { size: Size, rgb: Vec<u8> }

// core::cards
struct Card {
    id: CardId,
    output: String,
    is_written: bool,       // to the waiting folder. Nothing is done with it before that
    wanted: Vec<Action>,    // clicked or asked for, to do then
    running: Vec<Action>,   // begun and not finished
    is_leaving: bool,       // out of sight, and gone when nothing is left to do
    ...
}
enum Action { Copy, Save, Edit, Close }
enum Effect { Copy(CardId), Save(CardId), Edit(CardId), Discard(CardId), Reply(CardId, Result<Done, Failure>), Report(String) }
```

`Cards` takes clicks, results of workers and the time, and answers with effects and the
next moment when a card times out. What may be deleted, and when, is decided only there,
so that rule 3 of the [scope](scope.md#principles) can be tested without a compositor:

- `Discard` follows only from Close, `znip clear`, a timeout, or a Save, Copy or drag that has
  succeeded. If one fails, the card comes back.
- `is_leaving` is for `close_after_use`: the card is gone at once, but exists until then.
- A card does not time out while something is still to be done with it.
- A card whose monitor is gone shows on another one, or waits until there is one.

## One capture

```
 Request
    |
 Asking      worker asks zbspwm for the window or monitor
    |        (only for a window, select, or a screen if there are several and no --output)
 Capturing   session, buffer and frame; of every monitor for a region
    |
 Selecting   frozen picture, windows, pointer            (region, pick, select)
    |
 worker: turn, crop, thumbnail -> a card
```

Here the job ends, and the card owns the rest: a worker makes the PNG, and the command
gets its reply once that is in the waiting folder and, with `--copy` or `--save`, that is
done too. `--pick` selects before it captures: Asking, Selecting, Capturing. `select`
asks, captures and selects, and then captures again if a window was meant.

Only one job runs at a time. Up to five more wait their turn, and any after that are
refused. While the user selects, all are.

Each step is a variant of `enum Step` with the data that it needs, so that a buffer or
surface cannot outlive its step. Every step but Selecting has five seconds. `select` asks
for only 0.3 seconds and then goes on without windows, and once one monitor is frozen the
others have 0.3 seconds. These all end in one function that drops the step and replies:

- the time is up, for example because the monitor sleeps
- a session stops, a frame fails, or a surface is closed because its monitor is gone
- a worker fails or panics

If the command has gone away meanwhile, the capture goes on without a reply. Only
Selecting is cancelled then, since it covers the whole screen.

**No step shows or hides cards itself.** After every change, the cards are drawn as they
should be now, and the step alone says whether they may be seen: not while capturing a
monitor, and not while selecting.
So no failure can leave them hidden, and nothing that happens meanwhile, such as a
timeout, can put them into the picture.

## Threads

The event loop owns everything from Wayland. Workers get owned data, such as a
`Picture` or a file descriptor, and send back a `Finished` value through a calloop
channel. There are no locks but the one of the log, and all they share is the open file of a
copied capture, which nobody changes, and how many programs paste. Each piece of work has its own thread,
because there are never more than a few. Each has a guard that sends
`Finished::Died` when it is dropped without a result, so that a panic is a failure like
any other.

`znip quit` and the end of the compositor do this:

1. Take no more requests, and end the current job and the waiting ones with a reply.
2. Go on with the results of workers until no file is being written, including a save
   that was waiting for its PNG. Programs that paste are not waited for.
3. Remove the socket, let go of the lock, reply to `znip quit`, and end.

## Errors

Functions return `Result<_, String>` with a message for the user, as in zbspwm. Nothing
in the program needs to tell errors apart, except the three kinds in `Failure`. A lost
compositor is the one error that ends the daemon. Trouble with a client only ends its
connection.

## Order of work

Each line is a pull request. They are reviewed and merged one after the other.

| Pull request | Issues | Works afterwards |
|---|---|---|
| Checks, rules and CI | #2 | `dev/check.sh` |
| Config, file names, messages, zbspwm's answers | #4, #7 | Tests only |
| Daemon and commands: start, lock, quit, versions | #5 | `znip quit`, and starting two at once |
| Capturing and saving, with the headless tests | #3, #4, #6, #7, #8 | `znip screen` and `znip window` save a file |
| Waiting folder and cards, with Save, Close, `znip clear` and restarts | #9, #11 | Captures wait in the corner |
| Copy | #10 | The main feature |
| Region | #12, #32 | `znip region` and `znip select` |
| Scales, rotation, several monitors | #14 | |
| Picking | #13 | `znip window --pick`, once zbspwm can answer |
| Security review of everything | #15 | Ready for daily use |
| Dragging | #17 | |
| Sway, Hyprland | #18, #19 | |
