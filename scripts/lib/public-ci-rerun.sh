# shellcheck shell=bash
# shellcheck disable=SC2154  # the wait's state is rd_public_ci_wait's, which bash's dynamic scope lets these see
#
# What the wait for the public CI does about a job GitHub gave no runner (RD-1670-04): nothing
# failed, so once the job's run has ended the wait has `gh run rerun --failed` run the missing jobs
# again, every ten minutes for up to twelve hours, and watches the new attempt. In 1.66.0
# `platform (macos-15) / smoke` took six attempts and an hour and three quarters, each started by
# hand (RD-1580-04 only named the command); in 1.74.0 seven, with pauses of up to 80 minutes in which
# nobody asked for a runner (RD-1750-03).
#
# `--failed` runs every failed and cancelled job of the run again, so it is ordered only from an
# answer that shows all jobs of the ended run finished and none of them failed: a real failure ends
# the wait before (rd_public_ci_wait) and is never run again. The pauses do not hold the wait:
# the other runs are looked at meanwhile, a red one ends it, and so does RD_PUBLIC_CI_STOP. The
# branch stays until the wait ends. When no attempt gets a runner, or GitHub refuses the rerun, the
# wait ends with RD_PUBLIC_CI_NO_RUNNER_EXIT: without a green there is no tag either way.
#
# Sourced by public-ci.sh, never run.
#
# Environment:
#   RD_PUBLIC_CI_RERUN_FOR    seconds after a run first ended without a runner in which its missing
#                             jobs are run again (43200, twelve hours)
#   RD_PUBLIC_CI_RERUNS       how often at most (48: GitHub runs one run again fifty times); 0 switches
#                             it off: the wait then ends red at the first job without a runner
#   RD_PUBLIC_CI_RERUN_PAUSE  seconds before the first rerun (300); doubled before the next ones, up
#                             to ten minutes, or to this pause when it is longer
PUBLIC_CI_RERUN_FOR="${RD_PUBLIC_CI_RERUN_FOR:-43200}"
PUBLIC_CI_RERUNS="${RD_PUBLIC_CI_RERUNS:-48}"
PUBLIC_CI_RERUN_PAUSE="${RD_PUBLIC_CI_RERUN_PAUSE:-300}"
# The exit of a wait, of the release's `public-ci` step and of its chain that ended for want of a
# runner alone.
# shellcheck disable=SC2034  # read by the scripts that source public-ci.sh
RD_PUBLIC_CI_NO_RUNNER_EXIT=69

# `gh run view` of run $1: fields $2 through the jq program $3. After a rerun it asks for the new
# attempt by its number: the run keeps its id, and until GitHub shows the attempt the answer would
# be the old one's.
rd_public_ci_view() {
    local attempt="${RD_PUBLIC_CI_ATTEMPT[$1]:-}"
    gh run view "$1" --repo "$PUBLIC_REPO" ${attempt:+--attempt "$attempt"} --json "$2" --jq "$3" \
        2> /dev/null < /dev/null
}

# What a person does about the jobs without a runner.
rd_public_ci_no_runner_hint() {
    local run
    echo "a job without a runner did not fail. Once its run has ended, run what is missing again:" >&2
    for run in "${!RD_PUBLIC_CI_NO_RUNNER[@]}"; do
        echo "    gh run rerun $run --repo $PUBLIC_REPO --failed" >&2
    done
    echo "and when that is green start this again (a release with --resume): the run is taken over" >&2
}

# The last lines of a wait that ends for want of a runner, because of $1.
rd_public_ci_no_runner_end() {
    local names
    names="$(printf '%s, ' "${RD_PUBLIC_CI_NO_RUNNER[@]}")"
    echo "GitHub gave a job no runner, and nothing failed: ${names%, }; $1; the wait ends here, the other runs go on" >&2
    rd_public_ci_no_runner_hint
}

# Looks after run $1, which has a job without a runner and no failed one; $2 is 1 when this look
# read all its jobs as finished. Waits out the pause over as many looks as it takes, then has the
# missing jobs run again. Returns 1 when the wait is to end, which it has said.
rd_public_ci_rerun() {
    local run="$1" final="$2" status now since attempt answer pause count="${RD_PUBLIC_CI_RERUN_COUNT[$1]:-0}" i
    read -r _ status _ <<< "${RD_PUBLIC_CI_RUNS[$run]}"
    if [[ "$status" != completed ]]; then
        # Also a run somebody started again during the pause.
        RD_PUBLIC_CI_RERUN_DUE[$run]=""
        return 0
    fi
    [[ "$final" -eq 1 ]] || return 0
    now="$(rd_public_ci_now)"
    if [[ -z "${RD_PUBLIC_CI_RERUN_DUE[$run]:-}" ]]; then
        : "${RD_PUBLIC_CI_RERUN_SINCE[$run]:=$now}"
        since="${RD_PUBLIC_CI_RERUN_SINCE[$run]}"
        pause="$PUBLIC_CI_RERUN_PAUSE"
        for (( i = 0; i < count && pause < 600; i++ )); do pause=$(( pause * 2 )); done
        (( pause <= 600 || pause == PUBLIC_CI_RERUN_PAUSE )) || pause=600
        if (( count >= PUBLIC_CI_RERUNS || now + pause - since > PUBLIC_CI_RERUN_FOR )); then
            rd_public_ci_no_runner_end "no runner after $count more tries in $(( (now - since + 1800) / 3600 )) h"
            return 1
        fi
        RD_PUBLIC_CI_RERUN_DUE[$run]=$(( now + pause ))
        # The ceiling is one attempt's, not that of all of them.
        (( ceiling >= now + pause + PUBLIC_CI_CEILING )) || ceiling=$(( now + pause + PUBLIC_CI_CEILING ))
        echo "  $(date +%H:%M:%S) run $run ended without a runner for ${RD_PUBLIC_CI_NO_RUNNER[$run]}; try $(( count + 1 )) of $PUBLIC_CI_RERUNS follows in ${pause}s"
    fi
    (( now >= RD_PUBLIC_CI_RERUN_DUE[$run] )) || return 0
    # Without its number the new attempt could not be told from this one: asked again next look.
    attempt="$(gh run view "$run" --repo "$PUBLIC_REPO" --json attempt --jq .attempt 2> /dev/null < /dev/null)" \
        || attempt=""
    [[ "$attempt" =~ ^[0-9]+$ ]] || return 0
    if [[ -n "${RD_PUBLIC_CI_ATTEMPT[$run]:-}" ]] && (( attempt > RD_PUBLIC_CI_ATTEMPT[$run] )); then
        echo "  $(date +%H:%M:%S) run $run was started again by somebody else; attempt $attempt is waited for"
    else
        if ! answer="$(gh run rerun "$run" --repo "$PUBLIC_REPO" --failed 2>&1 < /dev/null)"; then
            rd_public_ci_no_runner_end "GitHub refused to run it again (${answer//$'\n'/ })"
            return 1
        fi
        attempt=$(( attempt + 1 ))
        RD_PUBLIC_CI_RERUN_COUNT[$run]=$(( count + 1 ))
        echo "  $(date +%H:%M:%S) run $run: the jobs without a runner run again, attempt $attempt"
    fi
    rd_public_ci_new_attempt "$run" "$attempt"
}

# Watches attempt $2 of run $1 from here on. What the last attempt left of it is dropped: its
# conclusion, and its jobs without a runner, so that they are reported again. A job that was green
# stays seen; the new attempt carries it along.
rd_public_ci_new_attempt() {
    local run="$1" url name key
    read -r _ _ _ url name <<< "${RD_PUBLIC_CI_RUNS[$run]}"
    RD_PUBLIC_CI_ATTEMPT[$run]="$2"
    RD_PUBLIC_CI_RERUN_DUE[$run]=""
    RD_PUBLIC_CI_RUNS[$run]="$run queued - $url $name"
    for key in "${!RD_PUBLIC_CI_JOBS[@]}"; do
        [[ "$key" != "$run/"* || "${RD_PUBLIC_CI_JOBS[$key]}" != "completed no-runner" ]] \
            || RD_PUBLIC_CI_JOBS[$key]=""
    done
    unset "RD_PUBLIC_CI_NO_RUNNER[$run]"
}
