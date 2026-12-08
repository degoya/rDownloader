#!/usr/bin/env bash
#
# scripts/public-branches.sh stale (owner, 2026-12-07): the public repository keeps only `main`;
# a branch with an open pull request, an unfinished run or a push younger than six hours stays,
# and one named after Claude goes regardless.
#
#   scripts/tests/public-branches.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

now=1800000000
day=$((now - 86400))
hour=$((now - 3600))
branches="main $day 0 0
ci/1.54.0 $day 0 0
ci/integration-1.54-w1 $hour 0 0
dependabot/cargo/cargo-compatible-1 $day 1 0
ci/integration-1.54-w2 $day 0 1
claude/fix-something $hour 1 1
feature/Claude-notes $hour 0 0"

NOW=$now run_status "$ROOT/scripts/public-branches.sh" stale <<< "$branches"
expect_status "stale reads the stream" 0
expect "an old leftover and every Claude name go, nothing else" \
    "ci/1.54.0 no open pull request, no unfinished run, 24 h old|claude/fix-something named after Claude|feature/Claude-notes named after Claude" \
    "$(paste -sd'|' <<< "$output")"
NOW=$now RD_BRANCH_MIN_AGE=600 run_status "$ROOT/scripts/public-branches.sh" stale <<< "ci/x $hour 0 0"
expect "the minimum age is the variable's" "ci/x no open pull request, no unfinished run, 1 h old" "$output"
run_status "$ROOT/scripts/public-branches.sh" prune
expect_status "prune wants a repository" 2

# The workflow that runs it: on a schedule, on the public repository, allowed to delete refs.
yml="$ROOT/.github/workflows/branch-hygiene.yml"
expect "it runs on a schedule" "schedule:" "$(grep -o 'schedule:' "$yml")"
expect "and may delete branches" "contents: write" "$(grep -o 'contents: write' "$yml")"
# shellcheck disable=SC2016 # the workflow's literal text
expect "through this script" 'scripts/public-branches.sh prune "$GITHUB_REPOSITORY"' \
    "$(grep -o 'scripts/public-branches.sh prune .*' "$yml")"

finish_tests "public-branches"
