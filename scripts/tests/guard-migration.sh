#!/usr/bin/env bash
#
# .claude/hooks/guard-migration.sh against a scratch repository: an edit of a migration that
# exists on `development` is refused, a new migration and any other file pass. Without jq in PATH
# it fails closed (RD-1560-40): an edit under a migrations directory, or one whose path it cannot
# read, is refused naming jq; any other edit passes.
#
# Pure bash and git, a second. The public export has no .claude/, and the test says so and passes
# there.
#
#   scripts/tests/guard-migration.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
HOOK="$ROOT/.claude/hooks/guard-migration.sh"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

if [[ ! -f "$HOOK" ]]; then
    echo "skip: no .claude/hooks/ in this tree (the public export)"
    exit 0
fi

SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
REPO="$SCRATCH/repo"
git init -q -b development "$REPO"
mkdir -p "$REPO/crates/rd-db/migrations"
echo 'CREATE TABLE a (id INTEGER);' > "$REPO/crates/rd-db/migrations/0001_a.sql"
echo 'notes' > "$REPO/notes.txt"
git -C "$REPO" add -A
git -C "$REPO" commit -qm base
APPLIED="$REPO/crates/rd-db/migrations/0001_a.sql"
NEW="$REPO/crates/rd-db/migrations/0002_b.sql"
OTHER="$REPO/notes.txt"
# A PATH with neither jq nor anything else: the hook's no-jq branch needs only bash's builtins.
NO_JQ="$SCRATCH/no-jq"
mkdir -p "$NO_JQ"

# deny|allow for the tool input JSON $2, the hook run with PATH $1.
decide() {
    local answer
    answer="$(printf '%s' "$2" | PATH="$1" "$BASH" "$HOOK")"
    if [[ "$answer" == *'"permissionDecision": "deny"'* ]]; then echo deny; else echo allow; fi
}
input() { printf '{"tool_name": "Edit", "tool_input": {"file_path": "%s", "new_string": "x"}}' "$1"; }

if command -v jq > /dev/null; then
    expect "with jq: an applied migration is refused" deny "$(decide "$PATH" "$(input "$APPLIED")")"
    expect "with jq: a new migration passes" allow "$(decide "$PATH" "$(input "$NEW")")"
    expect "with jq: another file passes" allow "$(decide "$PATH" "$(input "$OTHER")")"
else
    echo "skip: no jq on this machine for the cases with it"
fi

expect "without jq: an applied migration is refused" deny "$(decide "$NO_JQ" "$(input "$APPLIED")")"
answer="$(input "$APPLIED" | PATH="$NO_JQ" "$BASH" "$HOOK")"
expect_true "saying jq is missing" '[[ "$answer" == *"needs jq"* ]]'
expect "without jq: a new migration is refused as well" deny "$(decide "$NO_JQ" "$(input "$NEW")")"
expect "without jq: another file passes" allow "$(decide "$NO_JQ" "$(input "$OTHER")")"
expect "without jq: an edit whose content names migrations passes" allow \
    "$(decide "$NO_JQ" '{"tool_input": {"file_path": "/x/notes.md", "new_string": "see crates/rd-db/migrations/"}}')"
expect "without jq: an input whose path cannot be read is refused" deny \
    "$(decide "$NO_JQ" '{"tool_input": {"path": "/x/crates/rd-db/migrations/0001_a.sql"}}')"

finish_tests guard-migration
