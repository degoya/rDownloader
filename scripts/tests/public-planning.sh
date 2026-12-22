#!/usr/bin/env bash
#
# The planning gate of the public export (rd_public_check_planning, scripts/lib/public.sh,
# RD-1600-07) against hand-written trees: a line naming a job file under the roadmap or the
# working card for coding agents is refused, with the line; the exclude list, which has to name
# what it leaves out, is not read; a path that only looks alike passes; and the export's own
# scripts, which carry the pattern, pass too.
#
# Pure bash: it runs in a second. check.sh runs it when scripts/lib/ or scripts/tests/ change,
# and under --full.
#
#   scripts/tests/public-planning.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT

# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

# A fresh tree with file $1 holding line $2.
tree_with() {
    rm -rf "$SCRATCH/tree"
    mkdir -p "$SCRATCH/tree/$(dirname "$1")"
    printf '%s\n' "$2" > "$SCRATCH/tree/$1"
}

gate() {
    run_status bash -c 'source "$1/scripts/lib/public.sh"; rd_public_check_planning "$2"' _ "$ROOT" "$SCRATCH/tree"
}

tree_with README.md "A download manager. See the wiki."
gate
expect_status "a tree that names no planning passes" 0
expect_output "and says so" "none"

tree_with crates/x/src/lib.rs "//! \`$RD_T_JOBS/archive/120-01-x.md\` records that as open."
gate
expect_status "a source comment naming a job file is refused" 1
expect_output "naming the file and line" "./crates/x/src/lib.rs:1:"
expect_output "and how to say it instead" "Name a job by its id"

tree_with CHANGELOG.md "- The rule moved into $RD_T_CARD."
gate
expect_status "the working card is refused" 1

tree_with docs-public/x.md "see ($RD_T_MENTION/120-01-x.md)"
gate
expect_status "a path relative to docs/ is refused too" 1

tree_with scripts/public-exclude.txt "$RD_T_CARD"
gate
expect_status "the exclude list may name what it leaves out" 0

tree_with README.md "the roadmap (docs/roadmap.md), jobs and agents.md"
gate
expect_status "a path that only looks alike passes" 0

# shellcheck disable=SC2088 # text to look for, not a path
for named in "/home/cl""aude/projects/x" "/srv/sam""ba/x" "the Orch""estrator said so" "after rM""ail" "~/.con""fig/rdownloader/x.key"; do
    tree_with scripts/x.sh "# $named"
    gate
    expect_status "a line naming '$named' is refused" 1
done

rm -rf "$SCRATCH/tree"
mkdir -p "$SCRATCH/tree/scripts/lib"
cp "$ROOT/scripts/lib/public.sh" "$ROOT/scripts/export-public.sh" "$SCRATCH/tree/scripts/lib/"
gate
expect_status "the gate's own pattern does not name what it looks for" 0

finish_tests "public-planning"
