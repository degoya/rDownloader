#!/usr/bin/env bash
#
# scripts/lib/public-ci-version.sh (RD-1740-04): the coming release is read off the newest
# migration baseline of a commit, only when it is ahead of the tree's version, and a row that names
# no release ends the run before anything is exported.
#
#   scripts/tests/public-ci-version.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
# shellcheck source=../lib/public-ci-version.sh
source "$ROOT/scripts/lib/public-ci-version.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
TREE="$SCRATCH/tree"
git init -q "$TREE"
git -C "$TREE" commit -q --allow-empty -m base
coming() { rd_public_ci_coming_version "$TREE" HEAD "$1"; }
baselines() {
    mkdir -p "$TREE/$(dirname "$PUBLIC_CI_BASELINES")"
    printf '%s\n' "$1" > "$TREE/$PUBLIC_CI_BASELINES"
    git -C "$TREE" add -A
    git -C "$TREE" commit -qm baselines
}

expect "a tree without baselines: none" "" "$(coming 1.4.0)"
baselines 'const BASELINES: &[(&str, i64)] = &[("1.9.0", 5), ("1.10.0", 7)];'
expect "ahead of the version: the newest" "1.10.0" "$(coming 1.9.0)"
expect "at the version: none" "" "$(coming 1.10.0)"
expect "behind the version: none, the test says so itself" "" "$(coming 1.11.0)"
baselines 'const BASELINES: &[(&str, i64)] = &[
    ("1.9.0", 5),
    ("1.10.0", 7),
];'
expect "over several lines too" "1.10.0" "$(coming 1.9.0)"

for bad in '1.10' '1.10.0-beta.1' '1.10.0; id' ''; do
    baselines "const BASELINES: &[(&str, i64)] = &[(\"1.9.0\", 5), (\"$bad\", 7)];"
    run_status coming 1.9.0
    expect_status "'$bad' is refused" 1
    expect_output "naming the command" "scripts/migration-baselines.sh X.Y.Z"
done
expect "this repository's own table is read" "0" \
    "$(rd_public_ci_coming_version "$ROOT" HEAD 0.0.1 | grep -vcE '^[0-9]+\.[0-9]+\.[0-9]+$')"

finish_tests public-ci-version
