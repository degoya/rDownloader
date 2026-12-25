# shellcheck shell=bash
# shellcheck disable=SC2154  # the globals are release-pipeline.sh's, which sources this file
#
# Steps of scripts/release-pipeline.sh that run at once, each with evidence of its own: the two
# packages (run_steps_parallel, RD-140-06), and the local check beside the release candidate on
# GitHub (run_release_checks, RD-1620-21).
#
# A lane is a list of steps run one after the other; lanes run beside each other. Every step writes
# a part log of its own, and only the pipeline's own shell writes the evidence log: when a step has
# ended, its part goes in as one block under the header and the marker run_step writes, with the
# step's own exit code, byte count, start, end and tree. So two outputs never mix, and the gate
# reads a step of a lane exactly like a serial one.
#
# Expects from scripts/release-pipeline.sh, which sources it: LOG, NONCE, VERSION, RESUME, DO_PUSH,
# LOCAL_CHECK_STEPS and step_command, and lib/release-evidence.sh.

# Runs the steps $@ in turn, in a subshell of its own (run_lanes). The exit status is the step
# function's, written behind its output; a step that fails or says nothing ends its lane and names
# itself in $LOG.stop, which the public CI's wait reads (RD_PUBLIC_CI_STOP).
lane_run() {
    local id part started status
    set +e
    for id in "$@"; do
        part="$LOG.$id.part"
        started="$(date -Is)"
        # A subshell of its own: a step's `exit` or variables must not reach the lane.
        ( "$(step_command "$id")" ) > "$part" 2>&1
        status=$?
        printf '%s %s %s %s\n' "$status" "$started" "$(date -Is)" "$(step_tree)" > "$part.status.new"
        mv "$part.status.new" "$part.status"
        if [[ "$status" -ne 0 || ! -s "$part" ]]; then
            printf '%s\n' "$id" > "$LOG.stop.new"
            mv "$LOG.stop.new" "$LOG.stop"
            return 0
        fi
    done
}

# Files the ended step $1 of a lane in the evidence log and says how it ended. A failure goes to
# LANES_FAILED, the first one's exit to lanes_status. A part without a status — its lane was
# killed — counts as failed.
lane_record() {
    local id="$1" part="$LOG.$1.part" status=1 started="?" ended="?" tree=none bytes
    read -r status started ended tree 2> /dev/null < "$part.status" \
        || echo "!! [$id] left no exit status; counted as failed" >&2
    # An empty status file, which a full disk leaves, reads as an empty status: no pass either.
    [[ "$status" =~ ^[0-9]+$ ]] || status=1
    bytes="$(stat -c %s "$part" 2> /dev/null || echo 0)"
    {
        printf '\n===== STEP %s (%s) =====\n' "$id" "$started"
        cat "$part" 2> /dev/null || true
        # The marker starts a line of its own, also behind output that ends without one.
        [[ "$bytes" -eq 0 || -z "$(tail -c 1 "$part")" ]] || echo
        printf '##RD-STEP id=%s nonce=%s version=%s exit=%s bytes=%s started=%s ended=%s tree=%s\n' \
            "$id" "$NONCE" "$VERSION" "$status" "$bytes" "$started" "$ended" "$tree"
    } >> "$LOG"
    rm -f "$part" "$part.status"
    echo "==> [$id] exit $status, $bytes bytes of output ($started → $ended)"
    if step_without_runner "$id" "$status"; then
        echo "!! [$id] got no runner at GitHub (exit $status)" >&2
    elif [[ "$status" -ne 0 ]]; then
        echo "!! [$id] failed with exit $status" >&2
    elif [[ "$bytes" -le 0 ]]; then
        echo "!! [$id] exited 0 but produced no output; that is missing evidence, not a pass." >&2
        status=1
    else
        return 0
    fi
    LANES_FAILED+=("$id")
    [[ "$lanes_status" -ne 0 ]] || lanes_status="$status"
}

# Runs lanes beside each other, each argument one lane's steps separated by spaces, and records
# every step as it ends. A red lane does not end the others: what they find is worth keeping.
# Returns the first failed step's exit, 0 when none failed; LANES_FAILED names the failed ones.
run_lanes() {
    local lane id pid running lanes_status=0
    local -a ids=() pids=()
    local -A recorded=()
    LANES_FAILED=()
    rm -f "$LOG.stop"
    echo
    echo "==> [${*// /, }] in parallel, one lane each; output while they run:"
    for lane in "$@"; do
        for id in $lane; do
            ids+=("$id")
            rm -f "$LOG.$id.part" "$LOG.$id.part.status"
            echo "    tail -F $LOG.$id.part"
        done
    done
    for lane in "$@"; do
        # shellcheck disable=SC2086  # a lane's steps are words
        ( lane_run $lane ) &
        pids+=("$!")
    done
    while :; do
        # Asked before the parts are looked at, so the last look sees everything a lane left.
        running=0
        for pid in "${pids[@]}"; do if kill -0 "$pid" 2> /dev/null; then running=1; fi; done
        for id in "${ids[@]}"; do
            [[ -z "${recorded[$id]:-}" && -e "$LOG.$id.part.status" ]] || continue
            lane_record "$id"
            recorded[$id]=1
        done
        [[ "$running" -eq 1 ]] || break
        sleep "${RD_LANE_POLL:-1}"
    done
    for id in "${ids[@]}"; do
        [[ -z "${recorded[$id]:-}" ]] || continue
        if [[ -e "$LOG.$id.part" ]]; then
            lane_record "$id"
        else
            echo "==> [$id] not run: a step before it in its lane did not pass"
        fi
    done
    rm -f "$LOG.stop"
    return "$lanes_status"
}

# Which of the steps $@ still have to run, one per line; the others are named on stderr.
lane_due() {
    local id
    for id in "$@"; do
        if [[ "$RESUME" -eq 1 ]] && step_stands "$id"; then
            echo "==> [$id] already green in this run — skipped" >&2
        else
            echo "$id"
        fi
    done
}

lanes_stop() {
    echo "   the pipeline stops here; evidence so far: $LOG" >&2
    echo "   fix it, then: scripts/release-pipeline.sh $VERSION --resume" >&2
    exit "$1"
}

# Several steps at once, each in its own lane (RD-140-06): the two packages.
run_steps_parallel() {
    local id status=0
    local -a due
    mapfile -t due < <(lane_due "$@")
    if [[ ${#due[@]} -lt 2 ]]; then
        for id in ${due[@]+"${due[@]}"}; do run_step "$id" "$(step_command "$id")"; done
        return 0
    fi
    run_lanes "${due[@]}" || status=$?
    [[ "$status" -eq 0 ]] || lanes_stop "$status"
}

# The local check beside the candidate on GitHub (RD-1620-21, until then one after the other):
# test, clippy, web and sign-plugins in one lane, public-ci in the other, both on the merged,
# committed tree that is tagged. The tag needs both (evidence-gate). A red local check ends the
# wait for GitHub, and the candidate's run is not used; a red candidate lets the local check end,
# whose greens a --resume keeps as far as step_reads allows. Either ends the chain.
run_release_checks() {
    local id status=0 tree local_red=""
    local -a check candidate
    mapfile -t check < <(lane_due "${LOCAL_CHECK_STEPS[@]}")
    mapfile -t candidate < <(lane_due public-ci)
    if [[ ${#check[@]} -eq 0 || ${#candidate[@]} -eq 0 ]]; then
        for id in ${check[@]+"${check[@]}"} ${candidate[@]+"${candidate[@]}"}; do
            run_step "$id" "$(step_command "$id")"
        done
        return 0
    fi
    tree="$(step_tree)"
    # shellcheck disable=SC2034  # read by lib/public-ci.sh in the lane's subshell
    local RD_PUBLIC_CI_STOP="$LOG.stop"
    run_lanes "${check[*]}" "${candidate[*]}" || status=$?
    [[ "$status" -ne 0 ]] || return 0
    for id in "${LANES_FAILED[@]}"; do [[ "$id" == public-ci ]] || local_red="$id"; done
    echo >&2
    if [[ -n "$local_red" ]]; then
        echo "!! the local check is red ([$local_red]): the candidate's run on GitHub is not used, and nothing is tagged." >&2
        echo "   The tag needs both green for the same tree (${tree:0:12}); a fix is another tree, for which" >&2
        echo "   --resume runs again whatever no recorded green covers — $RD_PUBLIC_CI_CANDIDATE_WORKFLOW always." >&2
        # The exit says "no runner" only when that alone is missing.
        [[ "$status" -ne "$RD_PUBLIC_CI_NO_RUNNER_EXIT" ]] || status=1
    elif step_without_runner public-ci "$status"; then
        no_runner_stop
    else
        echo "!! the candidate is red on GitHub: nothing is tagged. The local check is green for tree ${tree:0:12}," >&2
        echo "   and --resume keeps each of its steps whose inputs a fix does not touch." >&2
    fi
    lanes_stop "$status"
}
