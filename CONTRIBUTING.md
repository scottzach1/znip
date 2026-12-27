# Contributing

The same way of working as zbspwm and vetaur.

## Commits

Commits follow [Conventional Commits](https://www.conventionalcommits.org):
`type(scope): summary`. Use the imperative, no full stop, and at most 72
characters. Sign every commit with GPG.

Every commit has a body with three parts:

1. **What changed and why**, including anything a reader would not expect.
2. **`Testing:`** how it was verified: the commands run, what they showed, and
   what was not tested. Only list checks that were really done.
3. **The issue**, as `Refs #12`, or `Closes #12` when the commit finishes it.
   Separate several with commas, as in `Refs #12, #13`, but give each `Closes`
   its own line. GitHub closes only the first issue in a list.

```
fix(capture): make rows a multiple of the pixel size

wlroots refuses other rows, so windows 1698 pixels wide could not be
captured. Use exactly three bytes per pixel.

Testing: unit tests for every width up to 5120, and captured windows of 1690
to 1710 pixels in river on the RTX 3080. Headless Sway only offers four bytes.

Refs #3
```

| Type | For |
|---|---|
| `feat` | New behaviour |
| `fix` | Corrected behaviour |
| `perf` | Same behaviour, faster or lighter |
| `refactor` | Same behaviour, different code |
| `test` | Tests only |
| `docs` | Documentation only |
| `build` | Cargo, toolchain, packaging |
| `ci` | GitHub Actions |
| `chore` | Anything else that does not change behaviour |
| `revert` | Undoing an earlier commit |

| Scope | For |
|---|---|
| `core` | Everything in the core crate |
| `capture` | Reading pixels from the compositor |
| `overlay` | Cards, the selection screen, and drawing them |
| `clipboard` | Offering captures to other programs |
| `desktop` | Asking the window manager about windows |
| `store` | Waiting captures and saved files |
| `cli` | Commands, the background process, its socket and workers |
| `edit` | The window to edit a capture |
| `dev` | Development scripts and hooks |
| `deps` | Dependency updates |

Leave the scope out when a change is project-wide. If it needs two scopes, it
is probably two commits. Mark a breaking change with `!`, as in `feat(cli)!:`,
and explain it in a `BREAKING CHANGE:` footer, which the hook also requires.

Hooks check the message, and look for secrets before each commit. Set them up once
per clone:

```sh
git config core.hooksPath dev/hooks
dev/tools.sh
```

## Checks

`dev/check.sh` runs everything that CI runs. It must pass before review.

When a mistake turns up that could happen again, add a rule for it with the fix:

1. Use a Clippy lint if one exists, in `Cargo.toml`.
2. To ban a function or type everywhere, use `disallowed-methods` or
   `disallowed-types` in `clippy.toml`.
3. For a pattern, or a rule for one crate, add an ast-grep rule in `dev/rules`
   with good and bad examples in `dev/rule-tests`.

The message must say why, and what to do instead. To make an exception, silence the
rule on that line and give the reason.

## Changes

1. Branch from `main` as `type/short-name`, for example `feat/capture`.
2. Commit in small steps that each build and pass the tests.
3. Run `dev/check.sh`.
4. Review the full diff locally with Gemini Neon, or Claude Fable when Neon is not
   available, and deal with the findings.
5. Open a pull request that links its issue. Its title follows the same format.
6. Once approved, rebase onto `main`, push the branch again, then fast-forward
   `main` and push it. GitHub marks the pull request as merged.

Do not use GitHub's merge button. Its rebase option recreates the commits
without their GPG signatures.

```sh
git switch main && git merge --ff-only feat/capture && git push
```

Feature branches may be force-pushed freely. Rewrite `main` only on purpose,
and with `--force-with-lease`.
