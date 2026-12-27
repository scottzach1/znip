# Security

**Status:** agreed in [#1](https://github.com/scottzach1/znip/issues/1). All of it is there. It was reviewed in [#15](https://github.com/scottzach1/znip/issues/15), before there were the editor and dragging.

znip runs as the logged-in user and handles pictures of whatever is on screen, which
can include passwords and private messages.

## What we defend against

| Threat | Response | Issue |
|---|---|---|
| Another user reading captures | Waiting captures and the socket live in `$XDG_RUNTIME_DIR`, with access for the owner only. Saved files get mode 0600. znip does not start unless that directory belongs to the user and gives others no access, and never falls back to `/tmp`. The folder for waiting captures has mode 0700 and must not be a link | [#5](https://github.com/scottzach1/znip/issues/5), [#7](https://github.com/scottzach1/znip/issues/7), [#11](https://github.com/scottzach1/znip/issues/11) |
| A program that chooses its app id to write somewhere else | An app id only becomes part of a file name. `/` and control characters are replaced, dots, `-` and spaces at the start are left out, and the length is limited | [#7](https://github.com/scottzach1/znip/issues/7) |
| `$WAYLAND_DISPLAY` that points somewhere else | Accept it only as a plain file name, as zbspwm does | [#5](https://github.com/scottzach1/znip/issues/5) |
| Overwriting a file | Create new files only, and add a number if the name is taken | [#7](https://github.com/scottzach1/znip/issues/7) |
| Running code from an app id | znip never runs a shell. It starts only itself, `znip-edit` from its own folder, and `notify-send`, with `--` before the message. Notifications can have markup, so `&` and `<` are escaped in them | [#2](https://github.com/scottzach1/znip/issues/2), [#5](https://github.com/scottzach1/znip/issues/5) |
| Copying something private by accident | Nothing goes to the clipboard unless the user asks or sets it. A clipboard manager may then keep it on disk | [#10](https://github.com/scottzach1/znip/issues/10) |
| Oversized, slow or damaged input | Limits on the size of messages, config, pictures and the log, and on how much waiting captures take up together. Checked arithmetic for sizes. At most five waiting requests. Time limits for zbspwm, for the compositor, for reading a request, and for programs that paste, of which at most 16 are served at once and 100 in a second. The daemon may open as many files as the system lets it, since each paste sends one. A program that pastes without end can still end the daemon where that is under some thousands, or if it is faster than the daemon, since the compositor then drops the connection. Waiting captures survive that | [#4](https://github.com/scottzach1/znip/issues/4), [#5](https://github.com/scottzach1/znip/issues/5), [#10](https://github.com/scottzach1/znip/issues/10), [#11](https://github.com/scottzach1/znip/issues/11) |
| Memory errors | No `unsafe`. An exception needs an `allow` with a reason and a safety comment | [#2](https://github.com/scottzach1/znip/issues/2) |
| Vulnerable or malicious dependencies | Few of them, locked, from crates.io only, and checked against published advisories. The editor needs over a hundred more for its window, and is a program of its own | [#2](https://github.com/scottzach1/znip/issues/2) |

znip uses no network.

## What to know about your captures

- Close and `znip clear` delete the file. If the capture was copied, it stays in the
  clipboard until something else is copied.
- A program that a card was dropped on gets a copy of the file, which stays after the card
  is closed, as the program may only read it later. At most the last ten are kept, in the folder of
  the waiting captures, until `znip clear` or the end of the session.
- The cards are small pictures of the captures, on top of everything. Whoever sees the
  screen sees them, also when it is shared or captured by another program.
- Without `cards.timeout` a waiting capture stays until it is closed or you log out. It is in
  memory, which the system may swap to disk.
- Only you can read a saved capture, but the folder that znip makes for them has the usual
  access, so others may be able to see the names.

## What we do not defend against

- **Malware running as the same user.** It can capture the screen without znip, and
  read the waiting captures.
- **A sandboxed program that can reach the socket.** Flatpak does not allow that by
  default. A bubblewrap or firejail profile that shares all of `$XDG_RUNTIME_DIR`
  does. Such a program could then ask for captures, but not read them over the socket.
- **The compositor and zbspwm.** znip trusts them.
- **A locked session.** `znip window` started by a script could still capture a window
  while the screen is locked. Hotkeys cannot start it, because zbspwm turns them off.

## Checks

`dev/check.sh` runs all of these, locally and on every pull request. The pull request
workflow also runs weekly, to catch new advisories.

| Check | Tool | What it does not see |
|---|---|---|
| Rust static analysis | Clippy, with stricter lints in `Cargo.toml` and banned functions in `clippy.toml` | Overflow in arithmetic, which panics in a debug build and wraps in a release |
| Our own rules | ast-grep, in `dev/rules` | Deliberate evasion. They catch honest mistakes |
| znip in a real compositor | A headless Sway for each test, skipped if it is not installed | river, and a real GPU |
| Dependency advisories, licences and sources | cargo-deny | A malicious release that nobody has reported. Build scripts run unconfined |
| Secrets anywhere in the history | gitleaks, also before each commit | Secrets without a known form |
| Secrets that still work | TruffleHog, which asks the provider when it finds one | The same |
| Workflow mistakes and vulnerabilities | actionlint, zizmor | What the actions do |
| Shell scripts | ShellCheck | |

`dev/tools.sh` downloads the tools at fixed versions, and verifies the programs every
time.
