# Security

znip runs as your user account and captures whatever is displayed on screen, which can include passwords, tokens, and private conversations. This document explains znip's protections, privacy trade-offs, threat boundaries, and automated checks.

The last full security review ([#15](https://github.com/scottzach1/znip/issues/15)) took place before the editor and drag-and-drop were added.

## Threat mitigations

| Threat | Mitigation |
|---|---|
| Another local user reading captures or hijacking IPC | The socket, lock, daemon log, and waiting folder live in `$XDG_RUNTIME_DIR`. znip verifies `$XDG_RUNTIME_DIR` is an absolute path owned by the current UID with no group/other permissions (`mode & 0o077 == 0`) and never falls back to `/tmp`. The waiting folder is created with mode `0700`, verified via `symlink_metadata` (must be a real directory, not a symlink), and every socket, log, waiting PNG, metadata file, dragged copy, and saved screenshot is created with mode `0600`. |
| Malicious window `app_id` causing path traversal or spoofing | An `app_id` is used only inside a filename stem. `/` plus control, invisible, and bidirectional formatting characters are replaced with `_`; leading `.`, `-`, and spaces are stripped; the `app_id` is capped at 100 bytes and the full filename stem at 200 bytes (defaulting to `capture` if empty). |
| Manipulated `$WAYLAND_DISPLAY` escaping `$XDG_RUNTIME_DIR` | Accepted only as a plain filename (non-empty, not `.` or `..`, containing no `/`). |
| Overwriting existing files or following symlinks on save | Saved screenshots use `O_CREAT \| O_EXCL` (`create_new`), appending `-2`, `-3`, etc. if the filename or a symlink already exists at that path. |
| Command injection via app IDs, filenames, or error text | znip never invokes a shell. Process spawning is confined to `programs.rs` (enforced by an `ast-grep` rule) and runs only `znip` itself, `znip-edit` resolved beside the running binary, `ffmpeg` with a path that znip has made, a camera as `/dev/videoN`, or one of two fixed names for sound, and `notify-send` with `--` before arguments. `&` and `<` are escaped before passing text to `notify-send` so notification daemons do not interpret markup. |
| Accidental clipboard exposure | Captures are never placed on the clipboard unless requested via `--copy`, clicking **Copy**, or setting `after_capture.copy = true`. Note that a clipboard manager may persist copied images to disk. |
| Oversized, slow, or malformed inputs and resource exhaustion | Hard size caps apply to config files (64 KiB), IPC lines (64 KiB), `zbspwm` replies (4 MiB), decoded PNGs (256 MiB, 8-bit RGB only), daemon logs (256 KiB, consecutive duplicates suppressed), waiting captures (500 MB), and dragged copies (100 MB / 10 files). Buffer sizes use checked arithmetic. IPC allows at most 32 concurrent readers (2 s timeout) and 5 queued capture jobs. Queries to `zbspwm` and compositor frames have timeouts. Clipboard/drag transfers cap at 16 concurrent readers and 100/s, with a 5 s stall timeout and 60 s total limit. The daemon raises its open-file limit (`RLIMIT_NOFILE`) to the hard limit so paste file descriptors do not starve the connection; however, on systems with a low hard limit (under a few thousand) or against a paster faster than the daemon, the compositor can still drop the connection, which ends the daemon. Waiting captures come back with the next one, but a copied picture is lost. |
| Malicious or swapped editor outputs | `znip-edit` only decodes 8-bit RGB PNGs within the 256 MiB limit. Before reading `{id}.edit`, the daemon verifies via `symlink_metadata` that it is a regular file (not a symlink or FIFO) and checks device/inode identity. |
| Memory safety bugs | Workspace-wide `#![deny(unsafe_code)]`; any future exception requires an explicit `allow` attribute with a reason and safety documentation. |
| Supply-chain and dependency risk | The `znip` daemon keeps a small, locked dependency set from `crates.io` only, checked against published advisories by `cargo-deny`. `znip-edit` pulls in a much larger GUI dependency tree (`eframe`/`egui`) and is therefore isolated as a separate executable launched only on demand. |

znip makes no network connections at runtime.

## Privacy notes for your captures

- **Closing vs. clipboard:** Clicking **Close** or running `znip clear` deletes waiting files from `$XDG_RUNTIME_DIR`. If you already copied a capture, it stays on the clipboard until something else is copied (or until `znip quit`, unless a clipboard manager holds it).
- **Recordings wait on disk:** Unlike screenshots, recordings that wait are in `$XDG_STATE_HOME/znip/` (`~/.local/state` by default, folder mode `0700`) and stay there after a logout or reboot, until you close their cards or run `znip clear`. A copied or dragged recording leaves a file there as described below, however large it is. That is the same file as the one of the card, so a program that changes it changes both.
- **Dragged copies:** Dropping the card of a screenshot onto another program leaves a copy in `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY/dragged/` so the target can read it after the card closes. Up to 10 recent dragged files (or 100 MB total) remain until evicted by newer drags, removed by `znip clear`, or cleared at logout.
- **Camera, microphone and system audio:** They are off until you switch them on in the bar before a recording. znip then keeps that choice for the next one, where the bar shows it, and `znip record --now` uses it without asking. It listens only from the start of a recording to its end. During a pause the microphone stays open, but nothing of it is kept. The camera is on from when the bar is there, always with its picture on the screen, until the recording ends.
- **Screen sharing:** Waiting cards sit on the `overlay` layer above normal windows. Anyone viewing your screen (including during screen sharing or recording by another tool) can see them.
- **Swap:** Without `cards.timeout`, waiting captures stay in `$XDG_RUNTIME_DIR` until closed or logout. Although tmpfs lives in RAM, the kernel may page it out to swap.
- **Saved folder permissions:** Saved PNG files have mode `0600` (readable only by you), but directories created by znip use your default umask, so other local users may still be able to list filenames depending on parent permissions.

## Out of scope for the threat model

- **Malware running as your user:** Any process under your UID can already capture the screen directly and read `$XDG_RUNTIME_DIR`.
- **Sandboxes exposing `$XDG_RUNTIME_DIR`:** Flatpak isolates `$XDG_RUNTIME_DIR` by default, but a `bubblewrap` or `firejail` profile that binds all of `$XDG_RUNTIME_DIR` exposes znip's socket. Such a process could trigger captures, though it cannot read image data back over the socket.
- **The compositor and `zbspwm`:** Both are trusted components of the desktop session.
- **Locked sessions:** A background script calling `znip window` could still capture a window while the screen is locked. Interactive hotkeys cannot trigger captures while locked when `zbspwm` disables them.

## Automated checks

`dev/check.sh` runs the full suite locally (or individual checks, such as `dev/check.sh main tests`). In CI, two GitHub Actions workflows, `checks` (`.github/workflows/checks.yml`) and `tests` (`.github/workflows/tests.yml`), run on pull requests, pushes to `main`, and on a weekly schedule to catch newly published advisories and upstream Arch Linux regressions.

A third workflow, `package` (`.github/workflows/package.yml`), builds the Arch package of each release from its tag. Only its last job can write to the repository, and it never replaces a file. The package itself is not signed.

Session tests launch headless Sway instances and require `sway`, `grim`, `wl-clipboard`, and `ffmpeg`; they run in the CI `tests` workflow and are skipped locally if those programs are absent.

| Check | Tool | Known blind spots |
|---|---|---|
| Static analysis | Clippy (strict lints in `Cargo.toml`, banned blocking APIs in `clippy.toml`) | Integer overflow in release builds (panics in debug, wraps in release) |
| Architectural rules | `ast-grep` (`dev/rules/`) | Deliberate circumvention; designed to catch honest mistakes |
| Compositor integration | Headless Sway 1.12 session tests | Does not cover river, real `zbspwm`, or real GPU drivers |
| Advisories, licences, sources | `cargo-deny` | Unreported malicious releases; build scripts run unconfined |
| Committed secrets | `gitleaks` (full history in CI and staged changes in `pre-commit`) | Unrecognized secret formats |
| Active/live secrets | `trufflehog` (verifies suspected secrets against providers) | Unrecognized secret formats |
| GitHub Actions hardening | `actionlint`, `zizmor` | Runtime behaviour inside third-party actions |
| Shell scripts | `shellcheck` | |

`dev/tools.sh` downloads every external tool at a pinned version and verifies the SHA-256 checksum of each archive when it is downloaded, and of each program on every run.
