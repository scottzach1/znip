# Code layout

[Architecture](architecture.md) explains how znip's components fit together and why. This document maps the files, shared types, capture pipeline, and threading model.

## Directory layout

```
crates/core/src/          pure logic: no Wayland, sockets, files, processes, or clock
  config.rs               Config schema, defaults, and TOML validation
  name.rs                 safe filename generation and file:// URI encoding
  geometry.rs             Point, Size, and Rect primitives
  picture.rs              Picture: pixel format conversion, transforms, crop, downscale
  message.rs              Request and Reply IPC types (newline-delimited JSON)
  cards.rs                Cards state machine: visibility, actions, timeouts, effects
  selection.rs            Selection: drag state and surface-to-pixel coordinate mapping
  bspwm.rs                zbspwm wire queries and JSON response parsers
  windows.rs              hit-testing, drag-to-window snapping, and occlusion math
  waiting.rs              waiting capture metadata, 500 MB room check, and free disk check
  recording.rs            the frame, control and bar of a recording, and its time as text
  sound.rs                mixing sounds that come in pieces with times
  matroska.rs             the stream of frames and sound with times that ffmpeg reads

crates/znip/src/
  main.rs                 CLI entry point and daemon dispatch
  cli.rs                  argument parsing, usage text, and exit codes
  client.rs               daemon discovery/startup, IPC exchange, user error reporting
  programs.rs             only place allowed to spawn processes (daemon, znip-edit, ffmpeg, notify-send)
  daemon.rs               App state, calloop event loop, and effect execution
  jobs.rs                 capture job state machine and queue
  editing.rs              tracking open znip-edit sessions and applying results
  recording.rs            the recording under way: frames, encoder worker, and its end
  session.rs              $XDG_RUNTIME_DIR validation, socket/log/waiting paths, and flock
  socket.rs               Unix listener, bounded request reader, and client replies
  wayland.rs              Wayland globals, output/seat/toplevel tracking, SCTK handlers
  capture.rs              ext-image-copy-capture-v1 sessions and shared-memory buffers
  card_view.rs            layer-shell card surfaces and pointer hit/drag tracking
  sound.rs                the clock of a recording, and the threads that listen
  camera.rs               finding cameras, and the thread that reads their pictures
  record_view.rs          bar before a recording, red frame, control, and camera box
  select_view.rs          frozen/live selection surfaces, stretched single-pixel patches, Escape key
  draw.rs                 tiny-skia card, button, icon, and drag-thumbnail rendering
  clipboard.rs            ext-data-control-v1 ownership and rate-limited paste workers
  drag.rs                 wl_data_device drag sources and drop handling
  desktop.rs              zbspwm socket client (run on workers)
  log.rs                  bounded, consecutive-deduplicated stderr logger (256 KiB cap)
  store.rs                config loading, waiting folder, dragged copies, atomic saving
  work.rs                 worker thread spawner with panic-safe completion guard

crates/edit/src/
  main.rs                 znip-edit arguments and exit codes
  daemon.rs               RLIMIT_NOFILE reset, socket notification, stdin close watcher
  edits.rs                tool state machine, coordinates, and undo stack
  paint.rs                shared tiny-skia renderer for window preview and PNG output
  window.rs               eframe/egui window, toolbar, input handling, and background save
  LiberationSans-Bold.ttf bundled bold font for text annotations and UI labels
  LiberationSans-LICENSE  SIL Open Font License 1.1

crates/png/src/
  lib.rs                  shared 8-bit RGB PNG size/read/write with 256 MiB decode limit

crates/znip/tests/session/  headless Sway integration tests with a stub zbspwm
crates/znip/examples/       test helpers: solid-colour window, synthetic pointer, greedy paster

dev/
  check.sh                parallel check runner matching CI
  tools.sh, tools.txt     pinned external check tools with SHA-256 verification
  hooks/                  commit-msg and pre-commit Git hooks
  rules/, rule-tests/     ast-grep architectural rules and test fixtures
  demo/                   record.py (README animations) and banner.sh (banner & social image)

packaging/
  PKGBUILD                Arch package, built from the tag of a release
  LIBRARIES-more          licences of libraries that do not bring their own text
```

## Core types

```rust
// core::message
enum Request { Capture(Capture), Pause, Clear, Edited(CardId), Quit }
struct Capture { target: Target, copy: bool, save: bool }
enum Target { Screen { output: Option<String> }, Window, Pick, Region, Select, Record { now: bool } }
struct Reply { version: String, result: Result<Done, Failure> }
enum Failure { Failed(String), Config(String), Cancelled }   // exit codes 1, 2, 3

// core::picture: always upright, tightly packed 3-byte RGB
struct Picture { size: Size, rgb: Vec<u8> }

// core::cards
struct Card {
    id: CardId,
    output: String,
    is_written: bool,       // PNG in waiting folder; actions wait until true
    wanted: Vec<Action>,    // requested actions queued for once written
    running: Vec<Action>,   // currently executing actions
    video: Option<Option<u32>>, // a recording, and its seconds if known; no Edit
    is_leaving: bool,       // hidden from view, discarded once nothing is running
    ...
}
enum Action { Copy, Save, Edit, Close }
enum Effect { Copy(CardId), Save(CardId), Edit(CardId), Discard(CardId), Reply(CardId, Result<Done, Failure>), Report(String) }
```

`Cards` is a pure state machine: it receives user actions, worker completions, and monotonic timestamps, returning `Effect`s and the next timeout instant. All deletion decisions live here so principle 3 in [scope.md](scope.md#principles) can be verified exhaustively without a compositor:

- `Effect::Discard` is emitted only after **Close**, `znip clear`, a card timeout, or a successful **Copy**, **Save**, or drag when `close_after_use` is true. If an action fails, the card becomes visible again.
- `is_leaving` hides a card immediately on `close_after_use` while keeping its backing state alive until pending work completes.
- Cards never time out while an action, edit, or drag is in progress.
- If a card's monitor disconnects, it moves to the first remaining monitor (or waits until one connects).

## Capture pipeline

Each capture advances through a sequence of `Step` variants:

```
 Asking      worker queries zbspwm for focused window/monitor or all placements
 Capturing   ext-image-copy-capture-v1 session, shm buffer, and frame for one target
 Freezing    parallel monitor captures across all active outputs
 Selecting   overlay surfaces waiting for pointer/keyboard choice
 Reading     worker un-rotates, crops, and generates the card thumbnail
```

| Command | Steps |
|---|---|
| `screen` | `Capturing` → `Reading` (preceded by `Asking` if multiple monitors exist and `--output` is omitted) |
| `window` | `Asking` → `Capturing` → `Reading` |
| `window --pick` | `Asking` → `Selecting` → `Capturing` → `Reading` |
| `region` | `Freezing` → `Selecting` → `Reading` |
| `select` | `Asking` → `Freezing` → `Selecting` → `Reading` (with `Capturing` before `Reading` when a window is chosen) |
| `record` | `Asking` → `Selecting` |

After `Selecting`, `record` hands over to `App::recording`, which is not a job, so screenshots work during a recording. Its card is added only when `ffmpeg` has finished the file.

Once `Reading` finishes, the job ends and hands ownership to `Cards`: a worker compresses and writes the PNG, and the CLI receives its reply once the write (and any requested `--copy` or `--save`) completes.

Only one capture job runs at a time. Up to 5 additional capture requests can queue; further requests are rejected, and any capture requested during `Selecting` is rejected immediately. New jobs pause while 3 PNG writes are already in flight to bound peak raw-pixel memory.

Each `Step` owns its Wayland buffers and surfaces, so dropping a step automatically cleans them up. Non-interactive steps time out after 5 seconds, with shorter budgets for `select`'s initial window query (0.3 s, falling back to region-only) and for remaining outputs once the first monitor freezes (0.3 s). Timeouts, stopped capture sessions, closed selection surfaces, and worker panics all route through a single failure path that drops the step and replies to the client.

If the CLI disconnects mid-capture, non-interactive captures continue without replying, whereas `Selecting` cancels immediately so an orphaned full-screen overlay cannot remain stuck on screen.

**Declarative card visibility.** Individual steps never show or hide card surfaces manually. On every loop iteration, `CardView::refresh` checks `App::hides_cards()`, which returns `true` only during monitor `Capturing`, `Freezing`, and `Selecting`. `refresh` also hides the cards of a monitor where they could be in a recording. No failure path can leave cards stuck hidden, and no timer event can reveal them mid-capture.

## Threading and shutdown

The single `calloop` event loop owns all Wayland objects. Background workers receive owned values (`Picture`, file descriptors, `Desktop` config) and return `Finished<Output>` over a `calloop` channel. Inside `crates/znip`, there are three mutexes, each held only for a moment: the stderr logger, the clock of a recording, and the newest picture of the camera. Other shared state is limited to a flag for each helper program that it is not needed any more, immutable `Arc<File>` handles for clipboard/drag readers and an atomic paste failure counter. Each task spawns a lightweight OS thread guarded by a `Drop` wrapper so a worker panic still delivers a completion event (`result: None`) to the event loop.

On `znip quit` or compositor disconnect:

1. Mark the daemon ending, stop and keep a recording, cancel any in-progress drag, and fail active or queued jobs (parking new non-`Quit` clients so they reconnect to a fresh daemon).
2. Keep running the event loop until all `Task::Write`, `Task::Save` and `Task::Record` workers finish, including saves queued behind an in-flight PNG write. Active paste transfers are not waited on.
3. Unlink the socket, release the lock file, remove the listener, drop parked clients, reply `Ok` to `znip quit`, and exit.

## Error handling

Internal functions return `Result<_, String>` carrying human-readable messages. Only the three `Failure` variants (`Failed`, `Config`, `Cancelled`) are distinguished programmatically for exit codes. Losing the Wayland compositor is the only error that terminates the daemon; client socket errors close only that client's connection.
