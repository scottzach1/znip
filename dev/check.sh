#!/usr/bin/env bash
# Runs every check that CI runs, in parallel. Usage: dev/check.sh [BASE [CHECK...]]
# BASE is the commit or branch to compare commit messages with. With names of checks, it
# runs only those.
# The checks are called through the list below.
# shellcheck disable=SC2329
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1

base=${1:-origin/main}
git rev-parse --verify --quiet "$base^{commit}" >/dev/null || {
	echo "$base is no commit or branch. Usage: dev/check.sh [BASE [CHECK...]]" >&2
	exit 2
}
tools=$(dev/tools.sh) || exit 1
PATH=$tools:$PATH
# Installs the toolchain first if needed, so parallel checks do not race to.
rustc --version >/dev/null || exit 1
logs=$(mktemp -d)
trap 'rm -r "$logs"' EXIT

lint() { cargo clippy --quiet --all-targets --locked -- -D warnings; }
tests() { cargo test --quiet --locked; }
# znip in a headless Sway. Only CI has to have one.
session() {
	if [ -z "${CI:-}" ] && ! { command -v sway && command -v grim && command -v wl-paste && command -v ffmpeg; } >/dev/null; then
		return 77
	fi
	# Cargo builds the helpers and the editor only when it runs all tests.
	cargo build --quiet --locked --bins --examples &&
		cargo test --quiet --locked --test session -- --ignored
}
format() { cargo fmt --check; }
rules() { ast-grep test --skip-snapshot-tests && ast-grep scan; }
dependencies() { cargo-deny --locked --all-features check; }
scripts() { shellcheck dev/*.sh dev/demo/*.sh dev/hooks/*; }
workflows() { actionlint && zizmor --offline --quiet .github; }
leaks() { gitleaks git --no-banner --redact --verbose .; }
# Asks the provider whether a suspected secret works, so it sends nothing
# unless it finds one.
live_secrets() { trufflehog git "file://$PWD" --results=verified --fail --no-update --log-level=0; }
commits() {
	local commit list
	list=$(git rev-list "$base..HEAD") || return 1
	for commit in $list; do
		git log -1 --format=%B "$commit" >"$logs/message" || return 1
		dev/hooks/commit-msg "$logs/message" committed || return 1
	done
}

checks=(lint tests session format rules dependencies scripts workflows leaks live_secrets commits)
if [ "$#" -gt 1 ]; then
	checks=("${@:2}")
fi
pids=()
for check in "${checks[@]}"; do
	"$check" >"$logs/$check" 2>&1 &
	pids+=("$!")
done
failed=0
for i in "${!checks[@]}"; do
	wait "${pids[$i]}"
	status=$?
	if [ "$status" = 0 ]; then
		echo "ok    ${checks[$i]}"
	elif [ "$status" = 77 ]; then
		echo "skip  ${checks[$i]}, which needs a program that is not installed"
	else
		failed=1
		echo "FAIL  ${checks[$i]}"
		sed 's/^/      /' "$logs/${checks[$i]}"
	fi
done
exit "$failed"
