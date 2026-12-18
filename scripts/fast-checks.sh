#!/bin/bash
# SPI-052: fast verification gate for the macOS release pipeline.
#
# Runs every required automated check, aggregates ALL failures (it does not
# stop at the first one), and exits non-zero if any check fails. The release
# workflow must run this gate before building or publishing anything.
#
# Usage:
#   bash scripts/fast-checks.sh
#
# Checks (all must pass):
#   - Locked library tests:         cargo test --locked --lib
#   - Behavior suite (non-ignored):  cargo test --locked --test behavior
#   - Dev-probes tests:              cargo test --locked --features dev-probes --lib --test behavior
#   - Python packaging tests:       python3 -m unittest discover ...
#   - Release-runner regression:    python3 -m unittest discover ...
#   - Clippy (all targets):         cargo clippy --locked --all-targets -- -D warnings
#   - Clippy (dev-probes targets):  cargo clippy --locked --all-targets --features dev-probes -- -D warnings
#
# The default and dev-probes configurations run independently (separate
# cargo invocations, SPI-064) so feature unification cannot hide a missing
# default dependency or a probe visibility problem.
#
# Formatting is not re-run here: `cargo fmt --all -- --check` is clean and is
# already enforced by CI on dev pushes and pull requests
# (.github/workflows/ci.yml).
#
# This script never publishes, releases, or writes anything remotely.
set -uo pipefail

cd "$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)" || exit 1

failures=()

run_check() {
  local name="$1"
  shift
  echo "== $name"
  if "$@"; then
    echo "-- PASS: $name"
  else
    echo "-- FAIL: $name"
    failures+=("$name")
  fi
  echo
}

run_check "library tests" cargo test --locked --lib
run_check "behavior suite" cargo test --locked --test behavior
run_check "dev-probes tests" cargo test --locked --features dev-probes --lib --test behavior
run_check "packaging tests" python3 -m unittest discover -s tests -p test_macos_package.py -v
run_check "release-runner tests" python3 -m unittest discover -s tests -p test_release_spi051.py -v
run_check "clippy" cargo clippy --locked --all-targets -- -D warnings
run_check "clippy (dev-probes)" cargo clippy --locked --all-targets --features dev-probes -- -D warnings

if [[ ${#failures[@]} -gt 0 ]]; then
  echo "FAST CHECKS FAILED (${#failures[@]}):"
  printf '  - %s\n' "${failures[@]}"
  exit 1
fi

echo "FAST CHECKS PASSED"