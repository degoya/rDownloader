#!/usr/bin/env bash
# shellcheck shell=bash
# shellcheck disable=SC2154  # `changed` and `full` are check.sh's, which sources this file
#
# The checks of scripts/ itself (RD-140-22), kept here so check.sh stays readable: `bash -n` and
# `shellcheck` over every tracked shell script, then every test under scripts/tests/. None of it
# compiles, and all of it together takes seconds.
#
# When: under --full, and whenever anything under scripts/ but its documentation, another tracked
# shell script, or anything under .github/ changed. Until RD-140-22 the tests ran only for scripts/lib/ and
# scripts/tests/, so a change to a script itself — the thing the tests are about — tested nothing. `actionlint` over the workflows runs
# under --full and whenever .github/ or sdk/ci/ changed (RD-191-09, audit K2).
#
# The lint runs at severity `warning`: errors and warnings fail the run, the info and style
# notes (quoting a literal `$` on purpose, `ls` in a pipe) do not. Project-wide settings are in
# scripts/.shellcheckrc. A machine without shellcheck or actionlint skips that one with a notice
# (docs/development.md says how to install both); bash -n and the tests still run. The `scripts`
# job of .github/workflows/ci.yml runs rd_script_lint and rd_workflow_lint with both installed, at
# the versions pinned there, so a lint finding cannot reach development unseen (RD-191-09 T03:
# until then shellcheck ran nowhere, because no machine had it).
#
# Every finding is recorded and the run goes on (RD-1110-15): each lint command and each test runs
# through check.sh's `attempt` (scripts/lib/stages.sh), and the run lists them all at the end.
#
# Expects from the caller: `step`, `skip`, `attempt`, `full` and `changed`, as check.sh defines
# them (`preflight_covered` when lib/check-reuse.sh set it), and the working directory at the
# checkout root. rd_script_lint and rd_workflow_lint need
# only `step` and `skip`; without `attempt` the first finding fails the caller.

# bash -n and shellcheck over every tracked shell script: scripts/ and what ships or runs beside
# it (packaging/, docker/, resources/, .claude/hooks/). Not the test fixtures, stand-ins for
# yt-dlp and the like that a test executes (RD-191-09 RA-TOOL-02).
rd_script_lint() {
    local -a files
    mapfile -t files < <(git ls-files '*.sh' '*.command' ':(exclude)*/tests/fixtures/*')

    step "bash -n over ${#files[@]} shell scripts"
    rd_lint_attempt rd_bash_parse "${files[@]}"

    if command -v shellcheck > /dev/null; then
        step "shellcheck $(shellcheck --version | sed -n 's/^version: //p') over ${#files[@]} shell scripts (severity warning)"
        rd_lint_attempt rd_shellcheck "${files[@]}"
    else
        echo
        echo "==> shellcheck is not installed; skipped (uv tool install shellcheck-py, or the"
        echo "    distribution's shellcheck package; docs/development.md)"
        skip "shellcheck" "not installed"
    fi
}

# actionlint over .github/workflows/ and the SDK's workflows (sdk/ci/, audit K2); it lints their
# `run:` blocks with shellcheck when that is installed.
rd_workflow_lint() {
    if command -v actionlint > /dev/null; then
        step "actionlint $(actionlint --version | head -n 1) over .github/workflows/ and sdk/ci/"
        rd_lint_attempt rd_actionlint
    else
        echo
        echo "==> actionlint is not installed; skipped (docs/development.md)"
        skip "actionlint" "not installed"
    fi
}

# Runs one lint command through check.sh's `attempt`, so a finding is recorded and the run goes
# on; without it — CI's `scripts` job sources this file alone — the command runs as it is, and
# the job's errexit ends it. Only the single command goes through `attempt`, never a function
# that calls `step` or `skip`: `attempt` runs it in a pipeline, whose subshell loses what those
# record.
rd_lint_attempt() {
    if declare -F attempt > /dev/null; then attempt "$@"; else "$@"; fi
}

rd_bash_parse() {
    local file failed=0
    for file in "$@"; do
        bash -n "$file" || failed=1
    done
    [[ "$failed" -eq 0 ]] || { echo "!! a script does not parse (above)" >&2; return 1; }
    echo "    every one parses"
}

# Side by side in batches of 16 (RD-1270-13; 192 files one after the other before), each batch's
# findings written to a file of its own and printed whole once all ended, so the output does not
# mix. A file's findings do not depend on its batch: shellcheck reads each script on its own and
# follows its `source` lines either way.
rd_shellcheck() {
    local out status=0 file
    out="$(mktemp -d)"
    printf '%s\0' "$@" | xargs -0 -n 16 -P "$(nproc 2> /dev/null || echo 4)" \
        bash -c 'shellcheck --severity=warning "$@" > "$(mktemp "$0/batch.XXXXXX")" 2>&1' "$out" \
        || status=$?
    for file in "$out"/batch.*; do [[ ! -s "$file" ]] || cat "$file"; done
    rm -rf "$out"
    [[ "$status" -eq 0 ]] || return 1
    echo "    clean"
}

rd_actionlint() {
    local failed=0
    actionlint || failed=1
    actionlint sdk/ci/*.yml || failed=1
    [[ "$failed" -eq 0 ]] || return 1
    echo "    clean"
}

# The tests that run alone, after the others, each with its reason (rd_script_tests).
RD_SCRIPT_TESTS_ALONE=scripts/lib/script-tests-alone.list

# Every test under scripts/tests/, each a stage of its own (RD-1110-15): a red test is recorded
# and the others run. Until 1.11 the first red test ended a --full run there, before the Rust and
# web stages and without a failure list.
#
# Side by side in RD_SCRIPT_TEST_LANES lanes (lib/jobs.sh, RD-1650-02; one after the other they were
# 310 s of a preflight's 350 s), the largest file first: a long test started last would run on
# alone. Then, one after the other, those lib/script-tests-alone.list names; one lane runs every
# test that way.
rd_script_tests() {
    local test
    local -a beside=() alone=()
    while IFS= read -r test; do
        if [[ "${RD_SCRIPT_TEST_LANES:-1}" -le 1 ]] || rd_script_test_alone "${test##*/}"; then
            alone+=("$test")
        else
            beside+=("script test: $test=$test")
        fi
    done < <(wc -c scripts/tests/*.sh | awk '$2 != "total" { print $1, $2 }' | sort -k1,1nr -k2 | cut -d' ' -f2-)
    [[ ${#beside[@]} -eq 0 ]] || rd_stages_lanes "$RD_SCRIPT_TEST_LANES" "${beside[@]}"
    for test in ${alone[@]+"${alone[@]}"}; do
        step "script test: $test"
        attempt "$test"
    done
}

# Whether the list names test $1, by its file name.
rd_script_test_alone() {
    [[ -f "$RD_SCRIPT_TESTS_ALONE" ]] && grep -qE "^${1//./\\.}[[:space:]]" "$RD_SCRIPT_TESTS_ALONE"
}

rd_script_checks() {
    local test touched workflows
    # A --full over content a preflight green covers up to the generators' output (audit C2,
    # lib/check-reuse.sh): integrate.sh's preflight ran exactly these minutes before.
    if [[ "$full" -eq 1 && "${preflight_covered:-0}" -eq 1 ]]; then
        skip "actionlint, bash -n, shellcheck and the script tests" "a recorded preflight green covers this tree up to generated files and documentation"
        return 0
    fi
    touched="$(grep -E '^scripts/|\.(sh|command)$' <<< "$changed" | grep -vE '\.md$' || true)"
    workflows="$(grep -E '^(\.github|sdk/ci)/' <<< "$changed" || true)"
    if [[ "$full" -eq 1 || -n "$workflows" ]]; then
        rd_workflow_lint
    else
        skip "actionlint" "nothing under .github/ or sdk/ci/ changed"
    fi
    # The workflows too: scripts/tests/release-assets.sh and workflow-shape.sh read them.
    if [[ "$full" -ne 1 && -z "$touched" && -z "$workflows" ]]; then
        skip "bash -n, shellcheck and the script tests" "no shell script, nothing under scripts/ but documentation and nothing under .github/ changed"
        return 0
    fi
    rd_script_lint
    rd_script_tests
}
