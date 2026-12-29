#!/usr/bin/env bash
#
# A job GitHub gives no runner, in scripts/lib/public-ci.sh's wait (RD-1670-04): once its run has
# ended the wait has the missing jobs run again by itself, a bounded number of times with growing
# pauses, and goes on with a green one. A job that failed for real ends the wait at once and
# nothing is run again, alone or beside one without a runner. When no attempt gets a runner, or
# GitHub refuses the rerun, the wait ends with an exit of its own, the reason and the command.
# RD_PUBLIC_CI_RERUNS=0 leaves what was there before. The chain's side is in release-chain.sh.
# A run whose id is known from its start is followed from the first look, listed or not (RD-1720-04).
#
# `gh` is a stand-in with attempts, and the clock its counter: nothing here sleeps or calls GitHub.
#
#   scripts/tests/public-ci-no-runner.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "${SCRATCH:?}"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export RD_PUBLIC_DIR="$SCRATCH/none" RD_PUBLIC_REPO=owner/repo RD_PUBLIC_CI_POLL=0
unset RD_PUBLIC_CI_STOP RD_PUBLIC_CI_RERUNS RD_PUBLIC_CI_RERUN_PAUSE RD_PUBLIC_CI_RERUN_FOR RD_PUBLIC_CI_TIMEOUT RD_PUBLIC_CI_CEILING
mkdir -p "$SCRATCH/bin"

# gh: run <id> stands at the attempt in $FAKE/<id>.attempt. $FAKE/<id>.<attempt>.run holds one
# `<status> <conclusion|->` per look, the last one staying; $FAKE/<id>.<attempt>.jobs the jobs as the
# --jq prints them, and $FAKE/<id>.<attempt>.jobs.<n> what the nth look at them finds instead (FAIL:
# no answer). An attempt that does not exist is an error, as on GitHub; with $FAKE/lag the first look
# at a new one finds none yet. Each look at a run moves the clock 60 s on, and once it stands at
# $FAKE/stop-at the local check is red. `run rerun` starts the next attempt of an ended run and
# writes down when; $FAKE/refuse holds the answer that refuses it. `run list` leaves a run out while
# $FAKE/<id>.unlisted exists, `run view` answers for it only after $FAKE/<id>.unread's number of
# looks, and `workflow run` answers with $FAKE/dispatched.
cat > "$SCRATCH/bin/gh" <<'EOF_GH'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/calls"
state() {
    local file="$FAKE/$1.$2.run"
    echo "$1 $(head -n 1 "$file") https://example.invalid/runs/$1 $(cat "$FAKE/$1.name")"
    [[ "$(wc -l < "$file")" -le 1 ]] || sed -i 1d "$file"
}
tick() {
    echo $(( $(cat "$RD_PUBLIC_CI_CLOCK") + 60 )) > "$RD_PUBLIC_CI_CLOCK"
    [[ ! -f "$FAKE/stop-at" ]] || (( $(cat "$RD_PUBLIC_CI_CLOCK") < $(cat "$FAKE/stop-at") )) || echo test > "$FAKE/stop"
}
case "$1 $2" in
    "run list")
        tick
        for file in "$FAKE"/*.attempt; do
            id="$(basename "$file" .attempt)"
            [[ ! -f "$FAKE/$id.unlisted" ]] || continue
            state "$id" "$(cat "$file")"
        done ;;
    "workflow run") cat "$FAKE/dispatched" ;;
    "run view")
        if [[ -s "$FAKE/$3.unread" ]]; then tick; sed -i 1d "$FAKE/$3.unread"; exit 1; fi
        attempt="$(cat "$FAKE/$3.attempt")"
        if [[ "$*" == *"--json attempt "* ]]; then echo "$attempt"; exit 0; fi
        if [[ "$*" =~ --attempt\ ([0-9]+) ]]; then
            asked="${BASH_REMATCH[1]}"
            [[ "$asked" -le "$attempt" ]] || exit 1
            attempt="$asked"
            if [[ -f "$FAKE/lag" && ! -f "$FAKE/lagged" ]]; then touch "$FAKE/lagged"; exit 1; fi
        fi
        if [[ "$*" == *"--json jobs "* ]]; then
            jobs="$FAKE/$3.$attempt.jobs"
            echo x >> "$FAKE/$3.$attempt.looks"
            look="$(wc -l < "$FAKE/$3.$attempt.looks")"
            [[ ! -f "$jobs.$look" ]] || jobs="$jobs.$look"
            [[ "$(cat "$jobs")" != FAIL ]] || exit 1
            cat "$jobs"
            # Somebody starts the next attempt by hand once this one's jobs were read.
            [[ ! -f "$FAKE/$3.$attempt.by-hand" ]] || echo $(( attempt + 1 )) > "$FAKE/$3.attempt"
        else
            tick
            state "$3" "$attempt"
        fi ;;
    "run rerun")
        [[ ! -f "$FAKE/refuse" ]] || { cat "$FAKE/refuse" >&2; exit 1; }
        attempt="$(cat "$FAKE/$3.attempt")"
        [[ "$(head -n 1 "$FAKE/$3.$attempt.run")" == completed\ * ]] \
            || { echo "run $3 cannot be rerun; This workflow is already running" >&2; exit 1; }
        echo $(( attempt + 1 )) > "$FAKE/$3.attempt"
        echo "$3 $(cat "$RD_PUBLIC_CI_CLOCK")" >> "$FAKE/reruns" ;;
    *) echo "fake gh: unexpected $*" >&2; exit 1 ;;
esac
EOF_GH
chmod +x "$SCRATCH/bin/gh"
export PATH="$SCRATCH/bin:$PATH"

cases=0
new_case() {
    cases=$((cases + 1))
    export FAKE="$SCRATCH/case-$cases"
    export RD_PUBLIC_CI_CLOCK="$FAKE/clock"
    mkdir -p "$FAKE"
    echo 0 > "$RD_PUBLIC_CI_CLOCK"
}
# attempt <run> <n> <name> <looks, comma-separated> <jobs line>...: what attempt n of a run shows.
attempt() {
    local run="$1" n="$2"
    echo "$3" > "$FAKE/$run.name"
    [[ -f "$FAKE/$run.attempt" ]] || echo 1 > "$FAKE/$run.attempt"
    tr ',' '\n' <<< "$4" > "$FAKE/$run.$n.run"
    shift 4
    printf '%s\n' "$@" > "$FAKE/$run.$n.jobs"
}
job() { echo "completed $1 https://example.invalid/jobs/$2 $3"; }
GREEN="$(job success 80 'rust (macos-15)')"
NONE="$(job no-runner 81 'platform (macos-15) / smoke')"
SMOKE="$(job success 82 'platform (macos-15) / smoke')"
GOING="in_progress - https://example.invalid/jobs/83 rust (macos-15)"
wait_ci() {
    run_status bash -c "set -euo pipefail; source '$ROOT/scripts/lib/public-ci.sh'
        rd_public_ci_wait ci/9.9.9 0123456789abcdef workflow_dispatch 0 $*"
}
reruns() { if [[ -f "$FAKE/reruns" ]]; then wc -l < "$FAKE/reruns"; else echo 0; fi; }
said() { grep -cF -- "$1" <<< "$output" || true; }

# --- no runner, then green ----------------------------------------------------------------------
new_case
attempt 8 1 CI "in_progress -,in_progress -,completed cancelled" "$GREEN" "$NONE"
attempt 8 2 CI "queued -,in_progress -,completed success" "$GREEN" "$SMOKE"
touch "$FAKE/lag"
wait_ci
expect_status "no runner, then one: green without anybody" 0
expect "one rerun" 1 "$(reruns)"
expect_true "of the missing jobs alone, and only once the run had ended" \
    'grep -qx "run rerun 8 --repo owner/repo --failed" "$FAKE/calls"'
expect_output "said beforehand, with try and pause" "try 1 of 48 follows in 300s"
expect "the job without a runner is reported once" 1 "$(said 'smoke: cancelled by GitHub, no runner took it')"
expect "and its green of the new attempt too" 1 "$(said 'platform (macos-15) / smoke: success')"
expect "a job green in the first attempt is not reported again" 1 "$(said 'rust (macos-15): success')"
expect_output "ending as every green does" "the public CI is green on 0123456789ab"
expect_true "nothing is called red" '! grep -q "is red" <<< "$output"'

# --- never a runner -----------------------------------------------------------------------------
new_case
for n in {1..80}; do attempt 8 "$n" CI "in_progress -,completed cancelled" "$GREEN" "$NONE"; done
export RD_PUBLIC_CI_RERUN_FOR=7200
wait_ci
expect_status "no runner in any attempt: an exit of its own" 69
unset RD_PUBLIC_CI_RERUN_FOR
expect_true "tried to the end of the time" '(( $(awk "END { print \$2 }" "$FAKE/reruns") > 7200 - 1200 ))'
expect_true "and not beyond it" '(( $(awk "END { print \$2 }" "$FAKE/reruns") <= 7200 + 300 ))'
expect_true "the first after the first pause" '[[ "$(awk "NR == 1 { print \$2 }" "$FAKE/reruns")" -ge 300 ]]'
expect "every further one after ten minutes" "600" \
    "$(sed -n 's/.* try \([2-9]\|[1-9][0-9]\) of 48 follows in \([0-9]*\)s.*/\2/p' <<< "$output" | sort -u | paste -sd' ')"
expect "and kept" "" \
    "$(awk 'BEGIN { pause = 300 } { if ($2 - last < pause) print "try " NR " too early"; last = $2; pause = 600 }' "$FAKE/reruns")"
expect_output "naming the reason and the job" \
    "GitHub gave a job no runner, and nothing failed: platform (macos-15) / smoke (https://example.invalid/jobs/81)"
expect_output "that it was tried" "no runner after $(reruns) more tries in 2 h"
expect_output "and the command" "    gh run rerun 8 --repo owner/repo --failed"
expect_true "not as red" '! grep -q "is red" <<< "$output"'

new_case
for n in {1..80}; do attempt 8 "$n" CI "completed cancelled" "$NONE"; done
wait_ci
expect_status "twelve hours of cancelled runs end as well" 69
expect "within the reruns GitHub allows a run" 48 "$(reruns)"

new_case
for n in 1 2 3; do attempt 8 "$n" CI "completed cancelled" "$NONE"; done
export RD_PUBLIC_CI_RERUNS=2 RD_PUBLIC_CI_RERUN_PAUSE=60
wait_ci
unset RD_PUBLIC_CI_RERUNS RD_PUBLIC_CI_RERUN_PAUSE
expect_status "number and pause are settings" 69
expect "two reruns" 2 "$(reruns)"
expect_output "the first pause" "try 1 of 2 follows in 60s"
expect_output "doubled" "try 2 of 2 follows in 120s"

# --- a real failure -----------------------------------------------------------------------------
for conclusion in failure timed_out cancelled; do
    new_case
    attempt 8 1 CI "in_progress -,completed failure" "$NONE" "$(job "$conclusion" 83 'rust (macos-15)')"
    wait_ci
    expect_status "$conclusion beside a job without a runner: red" 1
    expect "at once" 1 "$(wc -l < "$FAKE/8.1.looks")"
    expect "and nothing is run again" 0 "$(reruns)"
    expect_output "naming the failed job" "the public CI is red: rust (macos-15): $conclusion"
    expect_true "without the command" '! grep -q "gh run rerun" <<< "$output"'
done

new_case
attempt 8 1 CI "in_progress -,completed failure" "$(job failure 83 'rust (macos-15)')"
wait_ci
expect_status "a failed job alone: red" 1
expect "nothing is run again" 0 "$(reruns)"

new_case
attempt 8 1 CI "completed cancelled" "$NONE"
attempt 9 1 E2E "in_progress -" "$GOING"
job failure 90 smoke > "$FAKE/9.1.jobs.3"
wait_ci
expect_status "another workflow red during the pause: red at once" 1
expect_output "naming it" "the public CI is red: smoke: failure"
expect "nothing was run again" 0 "$(reruns)"

new_case
attempt 8 1 CI "in_progress -,completed failure" "$NONE" "$GOING"
echo FAIL > "$FAKE/8.1.jobs.2"
printf '%s\n' "$NONE" "$(job failure 83 'rust (macos-15)')" > "$FAKE/8.1.jobs.4"
export RD_PUBLIC_CI_RERUN_PAUSE=0
wait_ci
unset RD_PUBLIC_CI_RERUN_PAUSE
expect_status "the ended run's jobs unread, then not final, then red: red" 1
expect "and nothing was run again before they were known" 0 "$(reruns)"

new_case
attempt 8 1 CI "completed cancelled" "$NONE"
attempt 8 2 CI "completed failure" "$GREEN" "$(job failure 84 'platform (macos-15) / smoke')"
wait_ci
expect_status "a failure in the new attempt: red" 1
expect "after the one rerun" 1 "$(reruns)"

# --- the other workflows ------------------------------------------------------------------------
new_case
attempt 8 1 CI "completed cancelled" "$NONE"
attempt 8 2 CI "completed success" "$SMOKE"
attempt 9 1 E2E "in_progress -,in_progress -,completed cancelled" "$(job no-runner 91 'smoke (macos-15)')"
attempt 9 2 E2E "in_progress -,completed success" "$(job success 92 'smoke (macos-15)')"
wait_ci
expect_status "two runs without a runner, each with its own reruns: green" 0
expect "one each" "8 9" "$(cut -d' ' -f1 "$FAKE/reruns" | sort | paste -sd' ')"

# --- somebody starts the next attempt by hand ---------------------------------------------------
new_case
attempt 8 1 CI "completed cancelled" "$NONE"
attempt 8 2 CI "completed cancelled" "$NONE"
attempt 8 3 CI "in_progress -,completed success" "$SMOKE"
touch "$FAKE/8.2.by-hand"
wait_ci
expect_status "an attempt somebody else started is taken over: green" 0
expect "and none is ordered on top" 1 "$(reruns)"

# --- the rerun is refused -----------------------------------------------------------------------
new_case
attempt 8 1 CI "completed cancelled" "$NONE"
echo "run 8 cannot be rerun; Must have admin rights to Repository." > "$FAKE/refuse"
wait_ci
expect_status "a refused rerun: ends like no runner at all" 69
expect "asked once" 1 "$(grep -c '^run rerun' "$FAKE/calls" || true)"
expect_output "with GitHub's answer" "Must have admin rights to Repository."
expect_output "and the command" "    gh run rerun 8 --repo owner/repo --failed"

# --- the local check red during a pause ---------------------------------------------------------
new_case
attempt 8 1 CI "completed cancelled" "$NONE"
echo 180 > "$FAKE/stop-at"
export RD_PUBLIC_CI_STOP="$FAKE/stop"
wait_ci
unset RD_PUBLIC_CI_STOP
expect_status "the local check red during the pause: the wait ends" 1
expect_output "saying so" "the local check is red ([test])"
expect "without a rerun" 0 "$(reruns)"
expect_true "before the pause was over" '[[ "$(cat "$RD_PUBLIC_CI_CLOCK")" -lt 300 ]]'

# --- the ceiling counts from the rerun ----------------------------------------------------------
new_case
attempt 8 1 CI "completed cancelled" "$NONE"
attempt 8 2 CI "in_progress -,in_progress -,completed success" "$SMOKE"
export RD_PUBLIC_CI_CEILING=240
wait_ci
unset RD_PUBLIC_CI_CEILING
expect_status "a pause longer than the ceiling does not end the wait" 0

# --- switched off -------------------------------------------------------------------------------
new_case
attempt 8 1 CI "in_progress -" "$NONE"
export RD_PUBLIC_CI_RERUNS=0
wait_ci
unset RD_PUBLIC_CI_RERUNS
expect_status "0 tries: as before, exit 1" 1
expect "after one look, the run still going" 1 "$(wc -l < "$FAKE/8.1.looks")"
expect_output "the line of before" \
    "the public CI is red: platform (macos-15) / smoke: no runner, cancelled by GitHub (https://example.invalid/jobs/81); the wait ends here"
expect_output "with the command" "    gh run rerun 8 --repo owner/repo --failed"
expect "which is not run" 0 "$(reruns)"
expect_true "nor the attempt asked for" '! grep -q -- "attempt" "$FAKE/calls"'

# --- a run known from its start that the list lacks (RD-1720-04) -------------------------------
# Run 8 is listed and goes on for a while; run 9 is not, and only its id is known.
unlisted_case() {
    new_case
    attempt 8 1 CI "$1" "$GREEN"
    touch "$FAKE/9.unlisted"
}
LONG="$(printf 'in_progress -,%.0s' {1..20})completed success"
unlisted_case "$LONG"
attempt 9 1 Installers "in_progress -,completed cancelled" "$(job no-runner 91 'smoke (macos-15)')"
attempt 9 2 Installers "in_progress -,completed success" "$(job success 92 'smoke (macos-15)')"
export RD_PUBLIC_CI_RERUN_PAUSE=60
wait_ci 8 9
unset RD_PUBLIC_CI_RERUN_PAUSE
expect_status "a started run the list lacks: green with the others" 0
expect "looked at on the first pass" 0 \
    "$(awk '/^run view 9 / { print looks + 0; exit } /^run view 8 .*--json databaseId/ { looks++ }' "$FAKE/calls")"
expect "its job without a runner run again" 1 "$(reruns)"
expect_true "while the other run was still going" \
    '[[ "$(awk "/^run rerun 9 / { exit } /^run view 8 .*--json databaseId/ { looks++ } END { print looks + 0 }" "$FAKE/calls")" -lt 20 ]]'
expect_true "and reported as green" 'grep -q "^completed success Installers " <<< "$output"'

unlisted_case "$LONG"
attempt 9 1 Installers "in_progress -" "$(job failure 91 'smoke (macos-15)')"
wait_ci 8 9
expect_status "its failed job: red" 1
expect "at once" 1 "$(wc -l < "$FAKE/9.1.looks")"
expect_output "naming it" "the public CI is red: smoke (macos-15): failure"

unlisted_case "completed success"
attempt 9 1 Installers "completed success" "$(job success 91 'smoke (macos-15)')"
printf 'x\n%.0s' {1..5} > "$FAKE/9.unread"
wait_ci 8 9
expect_status "an id GitHub does not answer for yet: waited for, not red" 0
expect_true "not green without it either" 'grep -q "^completed success Installers " <<< "$output"'
expect "asked until it answered" 0 "$(wc -l < "$FAKE/9.unread")"

unlisted_case "completed success"
attempt 9 1 Installers "completed success" "$(job success 91 'smoke (macos-15)')"
printf 'x\n%.0s' {1..100} > "$FAKE/9.unread"
export RD_PUBLIC_CI_CEILING=600
wait_ci 8 9
unset RD_PUBLIC_CI_CEILING
expect_status "one it never answers for: not green" 1
expect_output "named at the ceiling" "never answered for: run 9"

new_case
attempt 9 1 Installers "in_progress -,completed success" "$(job success 91 'smoke (macos-15)')"
touch "$FAKE/9.unlisted"
wait_ci 9
expect_status "nothing listed at all, the known run green: green" 0
expect_true "without a word of a run that is missing" '! grep -q "no run for" <<< "$output"'

# The ids come from what `gh workflow run` answers; without an address in it there is none.
new_case
echo "https://github.com/owner/repo/actions/runs/52208363621" > "$FAKE/dispatched"
dispatch() {
    run_status bash -c "set -euo pipefail; source '$ROOT/scripts/lib/public-ci.sh'
        RD_PUBLIC_CI_STARTED=()
        rd_public_ci_dispatch ci/9.9.9 '[\"macos-15\"]'
        rd_public_ci_dispatch_workflow ci/9.9.9 installers.yml
        echo \"started: \${RD_PUBLIC_CI_STARTED[*]}\""
}
dispatch
expect_output "the id of every started run is kept" "started: 52208363621 52208363621"
expect_output "and gh's answer still printed" "https://github.com/owner/repo/actions/runs/52208363621"
: > "$FAKE/dispatched"
dispatch
expect_status "an answer without an address is no error" 0
expect_true "and adds no id" 'grep -qx "started: " <<< "$output"'
rm "$FAKE/dispatched"
dispatch
expect_status "a refused start stays one" 1

finish_tests public-ci-no-runner
