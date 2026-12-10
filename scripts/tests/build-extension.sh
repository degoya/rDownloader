#!/usr/bin/env bash
#
# The lint stage of scripts/build-extension.sh --test-only (RD-1560-37): oxlint over
# extension/src with extension/.oxlintrc.json and --deny-warnings, before the tests; a finding
# fails the run and the tests do not start; without web/'s oxlint the stage says so and the tests
# run. First against stub `node` and `oxlint` on a scratch tree, then, where web/node_modules
# holds oxlint, the real one over the real extension/src — green, and red with one violation
# built in.
#
# Pure bash, no network; the real half takes a second. check.sh runs it when scripts/ change.
#
#   scripts/tests/build-extension.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

# --- the stage, against stubs ------------------------------------------------------------------

TREE="$SCRATCH/stubbed"
export CALLS="$SCRATCH/calls"
mkdir -p "$TREE/scripts" "$TREE/extension/src" "$TREE/extension/test" "$TREE/web/node_modules/.bin" \
    "$SCRATCH/bin"
cp "$ROOT/scripts/build-extension.sh" "$TREE/scripts/"
printf '{}\n' > "$TREE/extension/.oxlintrc.json"
printf 'export const a = 1\n' > "$TREE/extension/src/a.js"
: > "$TREE/extension/test/a.test.mjs"
printf '#!/usr/bin/env bash\necho "node $*" >> "$CALLS"\n' > "$SCRATCH/bin/node"
# The stub finds what the word FINDING marks.
printf '#!/usr/bin/env bash\necho "oxlint $*" >> "$CALLS"\n! grep -rq FINDING extension/src\n' \
    > "$TREE/web/node_modules/.bin/oxlint"
chmod +x "$SCRATCH/bin/node" "$TREE/web/node_modules/.bin/oxlint"

stubbed() {
    : > "$CALLS"
    run_status env PATH="$SCRATCH/bin:$PATH" "$TREE/scripts/build-extension.sh" --test-only
}
lint_call="oxlint -c extension/.oxlintrc.json --deny-warnings extension/src"
test_call="node --test extension/test/a.test.mjs"

stubbed
expect_status "clean sources: green" 0
expect "the lint stage first, with the extension's config and every warning an error, then the tests" \
    "$lint_call
$test_call" "$(cat "$CALLS")"

printf 'FINDING\n' > "$TREE/extension/src/b.js"
stubbed
expect_status "a finding: red" 1
expect "and the tests do not start" "$lint_call" "$(cat "$CALLS")"

rm "$TREE/web/node_modules/.bin/oxlint"
stubbed
expect_status "no oxlint in web/node_modules: the tests alone" 0
expect_output "and the stage says why it did not run" "skipped, oxlint is not installed"
expect "only the tests ran" "$test_call" "$(cat "$CALLS")"

# --- the real oxlint over the real sources ---------------------------------------------------------

if [[ -x "$ROOT/web/node_modules/.bin/oxlint" ]] && command -v node > /dev/null; then
    TREE="$SCRATCH/real"
    mkdir -p "$TREE/scripts" "$TREE/extension/test" "$TREE/web"
    cp "$ROOT/scripts/build-extension.sh" "$TREE/scripts/"
    cp -R "$ROOT/extension/src" "$ROOT/extension/.oxlintrc.json" "$TREE/extension/"
    ln -s "$ROOT/web/node_modules" "$TREE/web/node_modules"
    printf "import test from 'node:test'\ntest('stands in for the suite', () => {})\n" \
        > "$TREE/extension/test/a.test.mjs"
    run_status "$TREE/scripts/build-extension.sh" --test-only
    expect_status "extension/src as it is: green, its one exception included" 0
    printf 'const unused = 1\n' > "$TREE/extension/src/built-in-violation.js"
    run_status "$TREE/scripts/build-extension.sh" --test-only
    expect_status "one unused variable built in: red" 1
    expect_output "and the finding names its file" "built-in-violation.js"
else
    echo "--   the real oxlint: skipped, web/node_modules holds none (pnpm --dir web install)"
fi

finish_tests "build-extension"
