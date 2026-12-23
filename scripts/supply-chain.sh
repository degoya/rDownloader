#!/usr/bin/env bash
#
# Asks today's advisory databases about this checkout, as the release candidate's `supply-chain` job
# does on GitHub (RD-1640-01): cargo-deny for the crates (bans, licences, sources, then the
# advisories of RustSec) and scripts/advisories.sh for the container's Python tools and the web
# interface's npm packages (OSV). The release chain runs it before the release commit and once more
# right before the candidate is exported.
#
#   scripts/supply-chain.sh     # exit 0 clean, 1 with a finding, 2 without an answer
#
# Every part runs, so one call names every finding, each advisory with its number, the package and
# the version that fixes it. 1 wins over 2: what is known to be open is open.
#
# The answer changes without the tree (1.63.0: three advisories overnight), so it is recorded and
# reused nowhere, and check.sh does not run it. It compiles nothing and needs the network. A finding
# is fixed by an update, or answered with its reason in deny.toml or scripts/advisories-allow.txt.
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
case "$#:${1:-}" in
    0:) ;;
    1:-h|1:--help) sed -n '2,18p' "$0"; exit 0 ;;
    *) echo "usage: scripts/supply-chain.sh" >&2; exit 2 ;;
esac
cd "$ROOT"

# What cargo-deny is called with: .github/actions/cargo-deny/action.yml's `command` and
# `command-arguments`, and the action's default `--all-features`. scripts/tests/workflow-shape.sh
# holds the two equal.
RD_DENY_ARGUMENTS="--all-features"
RD_DENY_TREE="check bans licenses sources -D unmatched-skip -D unnecessary-skip"
RD_DENY_ADVISORIES="check advisories"

found=0
silent=0

if ! cargo deny --version; then
    echo "supply-chain: cargo-deny does not run here, the crates are not checked (cargo install --locked cargo-deny)" >&2
    exit 2
fi

echo "==> crates: cargo deny $RD_DENY_TREE"
# shellcheck disable=SC2086  # the arguments are words
cargo deny $RD_DENY_ARGUMENTS $RD_DENY_TREE || case $? in
    # Its exit adds 2 for bans, 4 for licences and 8 for sources; a run that broke off ends with 1.
    1) echo "supply-chain: bans, licences and sources were not checked, cargo-deny broke off (above)" >&2
       silent=1 ;;
    *) found=1 ;;
esac

echo "==> crates: cargo deny $RD_DENY_ADVISORIES"
answer="$(mktemp)"
trap 'rm -f "$answer"' EXIT
status=0
# shellcheck disable=SC2086  # the arguments are words
cargo deny $RD_DENY_ARGUMENTS --format json $RD_DENY_ADVISORIES > "$answer" 2>&1 || status=$?
python3 "$ROOT/scripts/lib/deny-advisories.py" "$answer" "$status" || case $? in
    1) found=1 ;;
    *) silent=1 ;;
esac

echo "==> Python tools and npm packages: scripts/advisories.sh"
scripts/advisories.sh || case $? in
    1) found=1 ;;
    *) silent=1 ;;
esac

if [[ "$found" -ne 0 ]]; then
    echo "!! supply chain: open findings, each named above" >&2
    [[ "$silent" -eq 0 ]] || echo "!! and not every question was answered; there may be more" >&2
    exit 1
fi
if [[ "$silent" -ne 0 ]]; then
    echo "!! supply chain: not every question was answered (above); nothing is known to be open, and nothing to be clean" >&2
    exit 2
fi
echo "==> supply chain clean at $(date -Is); the answer holds for now, not for a later run"
