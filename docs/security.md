# Security

**Status:** agreed in #1. Nothing here is implemented yet.

znip runs as the logged-in user and handles pictures of whatever is on screen, which
can include passwords and private messages.

## What we defend against

| Threat | Response | Issue |
|---|---|---|
| Another user reading captures | Waiting captures and the socket live in `$XDG_RUNTIME_DIR`, with access for the owner only. Saved files get mode 0600. znip does not start unless that directory belongs to the user and gives others no access, and never falls back to `/tmp`. The folder for waiting captures has mode 0700 and must not be a link | #5, #7, #11 |
| A program that chooses its app id to write somewhere else | An app id only becomes part of a file name. `/`, control characters and leading dots are replaced, and the length is limited | #7 |
| `$WAYLAND_DISPLAY` that points somewhere else | Accept it only as a plain file name, as zbspwm does | #5 |
| Overwriting a file | Create new files only, and add a number if the name is taken | #7 |
| Running code from an app id | znip never runs a shell. It starts only itself and `notify-send`, with `--` before the message. Messages contain no app ids, paths or replies from other programs, because notifications can have markup | #2, #5 |
| Copying something private by accident | Nothing goes to the clipboard unless the user asks or sets it. A clipboard manager may then keep it on disk | #10 |
| Oversized, slow or damaged input | Limits on the size of messages, config and pictures, and on the number of waiting captures that are loaded. Checked arithmetic for sizes. At most five waiting requests. Time limits for zbspwm, for the compositor, for reading a request, and for programs that paste | #4, #5, #10, #11 |
| Memory errors | No `unsafe`. An exception needs an `allow` with a reason and a safety comment | #2 |
| Vulnerable or malicious dependencies | Few of them, locked, from crates.io only, and checked against published advisories | #2 |

znip uses no network.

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

The same tools as zbspwm: Clippy, ast-grep rules, cargo-deny, gitleaks, TruffleHog,
actionlint, zizmor and ShellCheck. #2 adds them, before any other code. The whole
project gets a review before daily use, in #15.
