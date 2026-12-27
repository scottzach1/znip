# Contributing

Contributions, bug reports, and pull requests are welcome.

## Reporting a bug

When opening an issue, include:

- **Compositor and version** (and window manager, such as `zbspwm` version or commit, if used)
- **Monitors and scales** (how many displays, resolutions, scale factors, and any rotation)
- **znip version** from `znip --version`
- **Error message** shown in the terminal or desktop notification
- **Daemon log**, if `$XDG_RUNTIME_DIR/znip-$WAYLAND_DISPLAY.log` exists and is non-empty

## Building

`rustup` automatically selects the toolchain defined in `rust-toolchain.toml` (`stable`, with `clippy` and `rustfmt`). You also need a C toolchain for linking (such as `base-devel` on Arch Linux) and OpenGL libraries for `znip-edit`.

```sh
cargo build --locked
```

To install your build without a package, make sure `~/.local/bin` is in your `PATH`. The two programs have to be in the same folder:

```sh
cargo build --release --locked
install -Dt ~/.local/bin target/release/znip target/release/znip-edit
znip quit   # the next capture starts the new version
```

### The Arch package

`packaging/PKGBUILD` builds the package from the tag of a release, not from your changes. When a release is published, the `package` workflow builds it in a clean container, installs it in another one without build tools, and adds it to the release as `znip-x86_64.pkg.tar.zst`. For a new version, change `pkgver` in the `PKGBUILD` before tagging. The build fails if a new library brings no licence text; add that to `packaging/LIBRARIES-more`, and update its checksum in the `PKGBUILD`.

## Running checks and tests

`dev/check.sh` runs the full suite of checks that CI runs, in parallel:

```sh
dev/check.sh
```

To run only specific checks, pass a base ref for commit-message checking followed by one or more check names:

```sh
dev/check.sh main tests
dev/check.sh origin/main lint format tests
```

Available checks: `lint`, `tests`, `session`, `format`, `rules`, `dependencies`, `scripts`, `workflows`, `leaks`, `live_secrets`, and `commits`.

- `dev/tools.sh` downloads the pinned helper tools (`actionlint`, `ast-grep`, `cargo-deny`, `gitleaks`, `shellcheck`, `trufflehog`, `zizmor`) into `${XDG_CACHE_HOME:-$HOME/.cache}/znip-tools/bin` and verifies their SHA-256 checksums on every run. The tools are x86_64 Linux programs, and downloading them needs `curl`, `unzip`, and `sha256sum`.
- `session` runs integration tests inside headless Sway instances. It requires `sway`, `grim`, `wl-clipboard` (`wl-paste`), and `ffmpeg`; locally it is skipped if any of those are missing.
- CI splits the suite into two workflows (`checks` and `tests`) running on pull requests, pushes to `main`, and weekly.

When fixing a bug class that could recur, add an automated guardrail alongside the fix:

1. Enable a Clippy lint in `Cargo.toml` if one covers it.
2. Ban a function or type workspace-wide via `disallowed-methods` or `disallowed-types` in `clippy.toml`.
3. For structural patterns or crate-specific rules, add an `ast-grep` rule in `dev/rules/` with passing and failing cases in `dev/rule-tests/`.

Explain in the lint message why the pattern is disallowed and what to use instead. Any inline suppression must state its reason.

Demo assets in `docs/media/` are generated from synthetic pages in a hidden headless session via `dev/demo/record.py`, and the banner is rendered by `dev/demo/banner.sh`.

## Commit messages and hooks

Enable the repository hooks once per clone:

```sh
git config core.hooksPath dev/hooks
dev/tools.sh
```

- `dev/hooks/pre-commit` scans staged changes with `gitleaks` to block secrets.
- `dev/hooks/commit-msg` checks every commit message locally, and CI runs the same check via `dev/check.sh ... commits`. GPG signing is **not** enforced by the hook or CI.

### Commit format

Commits follow [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary` (or `type: summary` for project-wide changes).

Write every commit message like this. The `commit-msg` hook checks everything except the imperative mood and the body text:

1. **Subject line:** `type(scope): summary` (or `type: summary`), imperative mood, no trailing period, at most 72 characters. Append `!` before `:` for breaking changes (e.g. `feat(cli)!: ...`).
2. **Blank line** immediately after the subject.
3. **Body** explaining what changed and why, including anything non-obvious.
4. **`Testing:` line** stating what commands were actually run, what they showed, and anything not tested.
5. **Issue reference** on its own line: `Refs #12` (comma-separated for multiple, e.g. `Refs #12, #13`) or `Closes #12` (each `Closes` on its own line, because GitHub only closes the first issue on a line).
6. **`BREAKING CHANGE:` footer** whenever the subject contains `!`.

Example:

```
fix(capture): make rows a multiple of the pixel size

wlroots refuses padded rows whose stride is not a multiple of the pixel
size, so windows 1698 pixels wide failed to capture. Use width times bytes
per pixel with no extra padding.

Testing: unit tests for every width up to 5120, and captured windows of
1690 to 1710 pixels in river. Headless Sway only offers 4-byte formats.

Refs #3
```

| Type | Meaning |
|---|---|
| `feat` | New user-visible behaviour |
| `fix` | Bug fix |
| `perf` | Performance or memory improvement without behaviour change |
| `refactor` | Code restructuring without behaviour change |
| `test` | Tests only |
| `docs` | Documentation only |
| `build` | Cargo, toolchain, or packaging changes |
| `ci` | GitHub Actions workflows |
| `chore` | Other maintenance that does not change behaviour |
| `revert` | Reverting an earlier commit |

| Scope | Area |
|---|---|
| `core` | `crates/core` |
| `capture` | Screen and window pixel capture |
| `overlay` | Floating cards, selection surfaces, and rendering |
| `clipboard` | Clipboard serving |
| `desktop` | Window manager queries |
| `store` | Config, waiting captures, and saved files |
| `cli` | CLI parsing, daemon lifecycle, socket, and workers |
| `edit` | `znip-edit` editor |
| `dev` | Development scripts, hooks, rules, and demo tools |
| `deps` | Dependency updates |

Omit the scope for project-wide changes. If a change spans two unrelated scopes, prefer two commits.

## Pull requests

1. Open an issue first if there is none, because every commit has to reference one.
2. Branch from `main` using `type/short-name` (for example `feat/capture`).
3. Keep commits small so each one builds and passes tests on its own.
4. Run `dev/check.sh` and fix any issues before opening the pull request.
5. Open a pull request linking the relevant issue, using the same Conventional Commits format for the PR title.

---

## Maintainer workflow

The rules below apply to the repository maintainer landing changes on `main`:

- **GPG signatures:** sign every commit with GPG.
- **Local review:** before opening or merging a pull request, review the full diff locally with Gemini Neon (or Claude Fable when Neon is unavailable) and address all findings.
- **Fast-forward merges only:** do not use GitHub's merge button, as its rebase option recreates commits without GPG signatures. Once approved, rebase onto `main`, push the feature branch, then fast-forward `main` locally and push:

```sh
git switch main && git merge --ff-only feat/capture && git push
```

GitHub automatically marks the pull request as merged. Feature branches may be force-pushed freely. A ruleset protects `main`: a commit can land only once the `checks` and `tests` jobs have passed on it, and nobody can rewrite or delete the branch.
