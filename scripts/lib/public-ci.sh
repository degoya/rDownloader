# shellcheck shell=bash
#
# The public CI run, shared by scripts/public-ci.sh and the release pipeline's `public-ci` step
# (RD-130-23, RD-140-22): export a tree to the public repository as a branch, let GitHub's
# runners check it on the platforms this machine cannot, and wait. The callers delete the branch
# when the wait ends, green or red (owner, 2026-12-07); a run stays readable by its address
# (scripts/ci-log.sh), and its failed jobs can be run again without the branch (RD-1580-04). What
# the wait does about a job without a runner is public-ci-rerun.sh's (RD-1670-04).
#
# Sourced, never run. Every function returns non-zero on a failure instead of exiting: the
# release pipeline calls its steps without errexit and reads the status itself.
#
# Environment:
#   RD_PUBLIC_DIR         the local clone of the public repository (~/projects/rDownloader-public)
#   RD_PUBLIC_REPO        the GitHub repository (degoya/rDownloader)
#   RD_PUBLIC_CI_TIMEOUT  seconds to wait for a run to appear at all (900)
#   RD_PUBLIC_CI_CEILING  seconds after which a run that is still going is given up (21600)
#   RD_PUBLIC_CI_POLL     seconds between two looks (60); each look asks for the runs and their jobs
#   RD_PUBLIC_CI_ADOPT    1 (default): a finished green run on the branch whose commit carries the
#                         same public tree counts and is recorded instead of run again; 0 runs it
#   RD_PUBLIC_CI_STOP     a file whose existence ends the wait: the release chain's local check ran
#                         red beside it, and the file names the step (RD-1620-21)
#   RD_PUBLIC_CI_CLOCK    tests only: a file whose number is the clock both limits are read on, in
#                         place of bash's SECONDS; the tests' stand-in gh moves it (RD-1300-02)
#
# No fixed deadline for a run that is going (RD-150-10): the 1.4.2 chain stopped after 5400 s
# with every job green and `docker` still running. Every job in ci.yml carries its own
# `timeout-minutes`, so GitHub ends a run by itself; the ceiling is the six hours a hosted job
# may run at most, and only catches a run whose jobs never leave the queue.
#
# Only the runner images no recorded green covers are dispatched (RD-160-06): a green run is
# recorded per image and tree (scripts/lib/verified.sh, rd_record_ci), and a tree that differs from
# a green one only in documentation and version lines — the release candidate against its wave's
# integration branch — counts as green; so do the migration baselines the release moves, whose
# tests run on Linux locally (RD_CI_RELEASE_OWN_FILES, RD-1560-28). A red run records nothing. With Linux and Windows green on
# record ci.yml's once-per-run jobs are left out too (`jobs=[]`, RD-1120-07): those runs passed
# them on the same content.
#
# The release candidate also dispatches the workflows of RD_PUBLIC_CI_RELEASE_WORKFLOWS beside
# ci.yml (owner, 2026-10-06): the export's push carries `[skip ci]`, so until 1.12 they first ran
# on the push to `main` after the tag. They are waited for with ci.yml's run, a red one holds the
# tag, and a green is recorded under the workflow's file name, like an image. Since RD-1270-10 a
# wave's integration branch runs them too (`scripts/public-ci.sh --release-workflows`, which
# `integrate.sh --public-ci` passes), so their greens are on record before the candidate exists
# and its step dispatches only what is left — as a rule Linux and macOS: since RD-1280-14 a wave
# runs Linux on GitHub only without a local green of it, so the candidate is where it runs. Self-update builds the tree
# twice, the second time with its own patch version raised, so the version a tree carries does not
# matter to it: a green before the release's version bump covers the candidate like the others.
#
# A red job or run ends the wait at once, naming it (RD-1270-10): until 1.27 a job red after ten
# minutes was printed and then waited past for the rest of the hour. The other runs go on on
# GitHub, so what they find is there to read, but nothing waits for them.

# shellcheck source=verified.sh
source "$(dirname "${BASH_SOURCE[0]}")/verified.sh"
# shellcheck source=public-ci-rerun.sh
source "$(dirname "${BASH_SOURCE[0]}")/public-ci-rerun.sh"

PUBLIC_DIR="${RD_PUBLIC_DIR:-$HOME/projects/rDownloader-public}"
PUBLIC_REPO="${RD_PUBLIC_REPO:-degoya/rDownloader}"
PUBLIC_CI_TIMEOUT="${RD_PUBLIC_CI_TIMEOUT:-900}"
PUBLIC_CI_CEILING="${RD_PUBLIC_CI_CEILING:-21600}"
PUBLIC_CI_POLL="${RD_PUBLIC_CI_POLL:-60}"
# Every platform ci.yml checks; read by the scripts that source this file.
# shellcheck disable=SC2034
RD_PUBLIC_CI_ALL="linux,windows,macos"
# The workflows a release candidate runs before its tag besides ci.yml (owner, 2026-10-06), each
# with its own defaults: the installers and the self-update as a user meets them, the kill and
# restart of axis B, the end-to-end runs on the three systems.
# shellcheck disable=SC2034
RD_PUBLIC_CI_RELEASE_WORKFLOWS=(e2e.yml recovery.yml self-update.yml installers.yml)
# The release binaries of the candidate, built, checked and smoke-tested on GitHub in place of the
# chain's local package steps when it runs with --push alone (RD-1520-07). Only the release step
# dispatches it, never a wave's integration branch, and its green covers exactly one tree
# (RD_CI_EXACT_ITEMS, verified-ci.sh).
# shellcheck disable=SC2034
RD_PUBLIC_CI_CANDIDATE_WORKFLOW=release-candidate.yml

# The line scripts/public-ci.sh opens its log with, the one it ends a green run with, and the
# patterns scripts/watch-run.sh tells a public-ci.log and its green by (RD-1300-03): one source, so
# a reworded line cannot turn a green log red. A log holds two runs when integrate.sh adds Linux.
rd_public_ci_log_opening() { echo "==> $1 (${2:0:12}, tree ${3:0:12}) on GitHub"; }
rd_public_ci_log_green() { echo "==> $1 (${2:0:12}) is green on GitHub ($3)$4"; }
# shellcheck disable=SC2034
RD_PUBLIC_CI_LOG_OPENING='^==> [^ ]+ \([0-9a-f]+, tree [0-9a-f]+\) on GitHub$'
# shellcheck disable=SC2034
RD_PUBLIC_CI_LOG_GREEN='^==> [^ ]+ \([0-9a-f]+\) is green on GitHub \('

# Whether the check that runs beside the wait ended red (RD_PUBLIC_CI_STOP), which is then said.
rd_public_ci_stopped() {
    [[ -n "${RD_PUBLIC_CI_STOP:-}" && -e "$RD_PUBLIC_CI_STOP" ]] || return 1
    echo "the local check is red ([$(cat "$RD_PUBLIC_CI_STOP")]): the candidate is not waited for, and its runs are not recorded" >&2
}

rd_public_ci_gh_ready() {
    command -v gh > /dev/null || { echo "gh is required to watch the public CI" >&2; return 1; }
    gh auth status --hostname github.com > /dev/null 2>&1 \
        || { echo "gh is not signed in to github.com (gh auth login)" >&2; return 1; }
}

# The runner images, one per line, of a comma-separated list of short names (linux, windows,
# macos) or runner images. The images are the ones ci.yml names; a new image there is a new line
# here.
rd_public_ci_images() {
    local item image
    local -a items
    IFS=',' read -r -a items <<< "$1"
    [[ ${#items[@]} -gt 0 ]] || { echo "no platform named" >&2; return 2; }
    for item in "${items[@]}"; do
        case "$item" in
            linux) image="ubuntu-24.04" ;;
            windows) image="windows-2025" ;;
            macos) image="macos-15" ;;
            ubuntu-*|windows-*|macos-*) image="$item" ;;
            *) echo "unknown platform: $item (linux, windows, macos or a runner image)" >&2; return 2 ;;
        esac
        printf '%s\n' "$image"
    done
}

# The JSON list ci.yml's `platforms` input takes, from the same comma-separated list.
rd_public_ci_platforms() {
    local images
    images="$(rd_public_ci_images "$1")" || return 2
    printf '[%s]\n' "$(sed 's/.*/"&"/' <<< "$images" | paste -sd, -)"
}

# Which of runner images $3... tree $2 of checkout $1 still needs a run on. Says for each image
# whether a recorded green covers it (rd_ci_covering) and leaves the others, in order, in the
# array RD_PUBLIC_CI_MISSING. Workflow file names are planned the same way.
rd_public_ci_plan() {
    local root="$1" tree="$2" image covering
    shift 2
    RD_PUBLIC_CI_MISSING=()
    for image in "$@"; do
        covering="$(rd_ci_covering "$root" "$tree" "$image")"
        if [[ -z "$covering" ]]; then
            RD_PUBLIC_CI_MISSING+=("$image")
            echo "  $image: to run"
        elif [[ "$covering" == "$tree" ]]; then
            echo "  $image: green for this tree already"
        else
            echo "  $image: green already for tree ${covering:0:12}, which differs only in documentation and version lines (migration baselines included)"
        fi
    done
}

# Deletes every ci/* branch of the public repository but $1: what a run that died during its wait left.
rd_public_ci_prune_stale() {
    local keep="$1" stale
    while read -r stale; do
        [[ -n "$stale" && "$stale" != "$keep" ]] || continue
        echo "deleting $stale, left from an earlier run"
        git -C "$PUBLIC_DIR" push origin --delete "$stale" || echo "could not delete $stale" >&2
    done < <(git -C "$PUBLIC_DIR" ls-remote --heads origin 'refs/heads/ci/*' \
        | awk '{ sub("^refs/heads/", "", $2); print $2 }')
}

# ci.yml's `jobs` input for tree $2 of checkout $1 (RD-1120-07): `[]` when recorded Linux and
# Windows greens cover the tree — a run is recorded only when all of it was green, once-per-run
# jobs included — and nothing otherwise, which leaves ci.yml's default, every one of them.
rd_public_ci_once_jobs() {
    local root="$1" tree="$2" image
    for image in ubuntu-24.04 windows-2025; do
        [[ -n "$(rd_ci_covering "$root" "$tree" "$image")" ]] || return 0
    done
    echo "[]"
}

# `gh workflow run $@`; the id in the address gh answers with goes into RD_PUBLIC_CI_STARTED.
rd_public_ci_start() {
    local answer
    answer="$(gh workflow run "$@")" || return
    [[ -z "$answer" ]] || echo "$answer"
    [[ ! "$answer" =~ /actions/runs/([0-9]+) ]] || RD_PUBLIC_CI_STARTED+=("${BASH_REMATCH[1]}")
}

# Starts ci.yml on branch $1 for the platforms in JSON list $2; $3, when given, is its JSON list of
# once-per-run `jobs`, $4 the coming release its tests are told (public-ci-version.sh).
rd_public_ci_dispatch() {
    local -a jobs=(${3:+-f "jobs=$3"} ${4:+-f "release_version=$4"})
    echo "starting ci.yml on $1 for $2${3:+, once-per-run jobs $3}${4:+, its tests as release $4}"
    rd_public_ci_start ci.yml --repo "$PUBLIC_REPO" --ref "$1" -f platforms="$2" "${jobs[@]}"
}

# Waits, before the release workflows are dispatched, until ci.yml's run on branch $1 at commit $2
# (an id above $3, rd_public_ci_earlier) has every `rust (<image>)` job on a runner — started or
# done — or has ended, for at most RD_PUBLIC_CI_HEAD_START seconds (600; 0 waits not at all), and
# says which. Always returns 0: it only orders the dispatches. RD-1560-30: dispatched together, the
# release workflows took the account's runners while ci.yml's `rust` jobs still waited for `web`,
# and `rust (windows-2025)`, the longest job of a wave, started at +11 min instead of +2 (1.55.0).
rd_public_ci_head_start() {
    local branch="$1" sha="$2" after="${3:-0}" limit="${RD_PUBLIC_CI_HEAD_START:-600}" start id rest jobs
    (( limit > 0 )) || return 0
    start="$(rd_public_ci_now)"
    echo "  the release workflows follow once ci.yml's platform jobs have their runners (at most ${limit}s)"
    while :; do
        # Said by the caller, which asks before it dispatches anything more.
        [[ -z "${RD_PUBLIC_CI_STOP:-}" || ! -e "$RD_PUBLIC_CI_STOP" ]] || return 0
        id=""
        while read -r id rest; do
            [[ "$id" =~ ^[0-9]+$ ]] && (( id > after )) && break
            id=""
        done < <(gh run list --repo "$PUBLIC_REPO" --workflow ci.yml --branch "$branch" --commit "$sha" \
            --event workflow_dispatch --json databaseId,status,conclusion,name,url \
            --jq ".[] | $RD_PUBLIC_CI_RUN_JQ" 2> /dev/null < /dev/null)
        if [[ -n "$id" ]]; then
            if [[ "$rest" == completed\ * ]]; then
                echo "  $(date +%H:%M:%S) ci.yml's run $id has ended; the release workflows follow"
                return 0
            fi
            jobs="$(gh run view "$id" --repo "$PUBLIC_REPO" --json jobs \
                --jq '.jobs[] | "\(.status) \(if (.conclusion // "") == "" then "-" else .conclusion end) \(.url) \(.name)"' \
                2> /dev/null < /dev/null)" || jobs=""
            # `<status> <conclusion> <url> <name>`: the rust legs, none of them still waiting.
            if awk '$4 == "rust" { rust = 1; if ($1 != "in_progress" && $1 != "completed") waiting = 1 }
                    END { exit !(rust && !waiting) }' <<< "$jobs"; then
                echo "  $(date +%H:%M:%S) ci.yml's platform jobs have their runners; the release workflows follow"
                return 0
            fi
        fi
        if (( $(rd_public_ci_now) - start >= limit )); then
            echo "  $(date +%H:%M:%S) ci.yml's platform jobs are not all on a runner after ${limit}s; the release workflows follow anyway"
            return 0
        fi
        sleep "$PUBLIC_CI_POLL"
    done
}

# Starts workflow $2 (a file name of RD_PUBLIC_CI_RELEASE_WORKFLOWS) on branch $1 with its defaults.
rd_public_ci_dispatch_workflow() {
    echo "starting $2 on $1"
    rd_public_ci_start "$2" --repo "$PUBLIC_REPO" --ref "$1"
}

# The workflow_dispatch runs already on branch $1 at public commit $2, read before anything is
# dispatched (RD-1550-01). The candidate's export makes the same commit again for the same tree
# (RD-1520-08), so a red run of an earlier attempt sits on exactly the branch and commit the new
# runs are dispatched for, and until 1.55 it ended the wait at once. Sets RD_PUBLIC_CI_AFTER to
# the highest of their ids, 0 for none — GitHub's run ids grow, so every run dispatched from here
# on lies above it — and names them. When GitHub does not answer, it is 0 and every run counts.
rd_public_ci_earlier() {
    local ids
    RD_PUBLIC_CI_AFTER=0 RD_PUBLIC_CI_STARTED=()
    if ! ids="$(gh api "repos/$PUBLIC_REPO/actions/runs?branch=$1&head_sha=$2&event=workflow_dispatch&per_page=100" \
        --jq '.workflow_runs[].id' 2> /dev/null < /dev/null)"; then
        echo "  the earlier runs on $1 could not be read; every run at ${2:0:12} is waited for" >&2
        return 0
    fi
    ids="$(awk '/^[0-9]+$/' <<< "$ids" | sort -n)"
    [[ -n "$ids" ]] || return 0
    # shellcheck disable=SC2034  # read by the callers, for rd_public_ci_wait
    RD_PUBLIC_CI_AFTER="$(tail -n 1 <<< "$ids")"
    echo "  $(wc -l <<< "$ids") earlier run(s) on $1 at ${2:0:12} are not waited for: $(paste -sd' ' - <<< "$ids")"
}

# The tree of public commit $1: from the local clone, or from GitHub when the clone lost it.
rd_public_ci_commit_tree() {
    git -C "$PUBLIC_DIR" rev-parse --verify --quiet "$1^{tree}" 2> /dev/null \
        || gh api "repos/$PUBLIC_REPO/git/commits/$1" --jq .tree.sha 2> /dev/null < /dev/null
}

# Which of $3... (runner images, release workflow file names) a finished green run on branch $1
# already checked, on a commit carrying public tree $2: "<item> <run id>" per line. A chain that
# ends after GitHub finished but before the step recorded it — 1.37.0, a restart during the wait —
# leaves such runs on ci/<version>; the re-export is a new commit of the same tree, and until this
# function every platform and workflow ran a second hour on it. An image counts when a green job
# of a green ci.yml run names it, like `rust (macos-15)`.
rd_public_ci_adoptable() {
    local branch="$1" public_tree="$2" id path sha item jobs
    shift 2
    local -A covered=()
    while read -r id path sha; do
        [[ -n "$sha" && "$(rd_public_ci_commit_tree "$sha")" == "$public_tree" ]] || continue
        path="${path##*/}"
        path="${path%%@*}"
        if [[ "$path" != ci.yml ]]; then
            covered[$path]="$id"
            continue
        fi
        jobs="$(gh run view "$id" --repo "$PUBLIC_REPO" --json jobs \
            --jq '.jobs[] | "\(.status) \(if (.conclusion // "") == "" then "-" else .conclusion end) \(.url) \(.name)"' \
            2> /dev/null < /dev/null | awk '$2 == "success"')" || continue
        for item in "$@"; do
            ! grep -qF "($item)" <<< "$jobs" || covered[$item]="$id"
        done
    done < <(gh api "repos/$PUBLIC_REPO/actions/runs?branch=$branch&event=workflow_dispatch&status=success&per_page=100" \
        --jq '.workflow_runs[] | "\(.id) \(.path) \(.head_sha)"' 2> /dev/null < /dev/null)
    for item in "$@"; do
        [[ -z "${covered[$item]:-}" ]] || echo "$item ${covered[$item]}"
    done
}

# Records for tree $2 of checkout $1 what rd_public_ci_adoptable finds on branch $3 for public
# tree $4 among $5..., and leaves the rest, in order, in the array RD_PUBLIC_CI_LEFT.
rd_public_ci_adopt() {
    local root="$1" tree="$2" branch="$3" public_tree="$4" item id
    shift 4
    local -A adopted=()
    RD_PUBLIC_CI_LEFT=("$@")
    [[ "${RD_PUBLIC_CI_ADOPT:-1}" != 0 && $# -gt 0 ]] || return 0
    while read -r item id; do
        [[ -n "$item" ]] || continue
        echo "  $item: green already on $branch for this content (run $id); recorded, not run again"
        adopted[$item]=1
    done < <(rd_public_ci_adoptable "$branch" "$public_tree" "$@")
    [[ ${#adopted[@]} -gt 0 ]] || return 0
    rd_record_ci "$root" "$tree" "${!adopted[@]}" || return 1
    RD_PUBLIC_CI_LEFT=()
    for item in "$@"; do
        [[ -n "${adopted[$item]:-}" ]] || RD_PUBLIC_CI_LEFT+=("$item")
    done
}

# The jobs of run $1 that changed since the last look, one line each, and every job that failed
# the moment it is seen failed (RD-1100-13): a Windows job that is red 50 minutes before the run
# ends is worth those 50 minutes. Keeps what it saw in the caller's associative array
# RD_PUBLIC_CI_JOBS ("<run>/<job>" → "<status> <conclusion>"), and the first failed job as
# "<name>: <conclusion> (<url>)" in the caller's RD_PUBLIC_CI_RED, which ends rd_public_ci_wait
# (RD-1270-10). A job still queued says nothing. A job GitHub cancelled before its first step got
# no runner: it reads `no-runner`, and the caller's RD_PUBLIC_CI_NO_RUNNER holds the names under
# its run, since nothing failed and another attempt is the way on (RD-1580-04, RD-1670-04). Returns
# 0 only when the answer was read and shows every job finished.
rd_public_ci_jobs() {
    local run="$1" jobs status conclusion url name key none="" open=0
    jobs="$(rd_public_ci_view "$run" jobs \
        '.jobs[] | "\(.status) \(if (.conclusion // "") == "" then "-"
            elif .conclusion == "cancelled" and ((.steps // []) | length) == 0 then "no-runner"
            else .conclusion end) \(.url) \(.name)"')" || return 1
    [[ -n "$jobs" ]] || return 1
    while read -r status conclusion url name; do
        [[ -n "$status" ]] || continue
        [[ "$status" == completed ]] || open=1
        [[ "$status $conclusion" != "completed no-runner" ]] || none+="${none:+, }$name ($url)"
        key="$run/$name"
        [[ "${RD_PUBLIC_CI_JOBS[$key]:-}" != "$status $conclusion" ]] || continue
        RD_PUBLIC_CI_JOBS[$key]="$status $conclusion"
        case "$status $conclusion" in
            "completed success"|"completed skipped"|"completed neutral")
                echo "  $(date +%H:%M:%S) $name: $conclusion" ;;
            "completed no-runner")
                echo "  $(date +%H:%M:%S) $name: cancelled by GitHub, no runner took it"
                [[ "$PUBLIC_CI_RERUNS" -ne 0 || -n "${RD_PUBLIC_CI_RED:-}" ]] || RD_PUBLIC_CI_RED="$name: no runner, cancelled by GitHub ($url)" ;;
            completed\ *)
                echo "  $(date +%H:%M:%S) $name: $conclusion — failed"
                echo "!! $name: $conclusion — scripts/ci-log.sh $url" >&2
                [[ -n "${RD_PUBLIC_CI_RED:-}" ]] || RD_PUBLIC_CI_RED="$name: $conclusion ($url)" ;;
            in_progress\ *) echo "  $(date +%H:%M:%S) $name: started" ;;
        esac
    done <<< "$jobs"
    unset "RD_PUBLIC_CI_NO_RUNNER[$run]"
    [[ -z "$none" ]] || RD_PUBLIC_CI_NO_RUNNER[$run]="$none"
    return "$open"
}

# Runs as gh lists them ("<id> <status> <conclusion|-> <url> <name>") as the lines this file
# prints and the release pipeline reads: "<status> <conclusion> <name> <url>".
rd_public_ci_runs_text() {
    awk '{ status = $2; conclusion = ($3 == "-" ? "" : $3); url = $4
           $1 = $2 = $3 = $4 = ""; sub(/^ +/, "")
           print status " " conclusion " " $0 " " url }'
}

# One run as the line above, from gh's JSON — for `run list` per element, for `run view` whole.
RD_PUBLIC_CI_RUN_JQ='"\(.databaseId) \(.status) \(if (.conclusion // "") == "" then "-" else .conclusion end) \(.url) \(.name)"'

# The clock the start deadline and the ceiling are read on: bash's SECONDS, or the number in the
# file RD_PUBLIC_CI_CLOCK, so a test decides when a limit passes instead of the machine's load
# (RD-1300-02: one look within a second under load).
rd_public_ci_now() {
    if [[ -n "${RD_PUBLIC_CI_CLOCK:-}" ]]; then cat "$RD_PUBLIC_CI_CLOCK"; else echo "$SECONDS"; fi
}

# Notes run line $1 in the caller's RD_PUBLIC_CI_RUNS (id → line) and prints it when it changed.
rd_public_ci_note() {
    local id status conclusion url name
    read -r id status conclusion url name <<< "$1"
    [[ -n "$id" && "${RD_PUBLIC_CI_RUNS[$id]:-}" != "$1" ]] || return 0
    RD_PUBLIC_CI_RUNS[$id]="$1"
    echo "  $(date +%H:%M:%S) run $name ($url): $status$([[ "$conclusion" == - ]] || echo " $conclusion")"
}

# Waits for every run on branch $1 at commit $2 — only those of event $3 when given, and only
# those with an id above $4 when given (rd_public_ci_earlier) — and for the runs with the ids $5...
# to finish, and prints them. Returns 0 when all of them succeeded (or were skipped), 1 at once when
# a job or a run failed (RD-1270-10), when no run appeared within RD_PUBLIC_CI_TIMEOUT, or when one
# was still going at RD_PUBLIC_CI_CEILING, and RD_PUBLIC_CI_NO_RUNNER_EXIT when nothing failed but
# a job got no runner in any attempt (public-ci-rerun.sh). It prints only what changed: a job that
# started, finished or failed (rd_public_ci_jobs), a run that appeared or finished.
#
# How it looks (RD-1120-06, audit A3). A run started here is known by its id and followed from the
# first look, listed or not (RD-1720-04): in 1.71.0 two the first list lacked were not looked at
# until all others had ended. One GitHub does not answer for yet is neither green nor red and keeps
# the wait open. `gh run list` finds the others; it is asked until it names a run, and the start
# deadline holds until one was seen. Each run is asked for by its id (`gh run view`), and a failed
# or empty answer keeps what was seen last. The ceiling stays the one limit. "Every run completed"
# is read twice: the second look lists again, so a run of another workflow that appeared meanwhile
# is waited for too, and asks every known run again by its id.
rd_public_ci_wait() {
    local branch="$1" sha="$2" event="${3:-}" after="${4:-0}" listed line deadline ceiling id rest runs now
    local waiting_said=0 confirming=0 seen=0 listing=1 found unread missing
    local -a filter=()
    # Read by the functions called below, which bash's dynamic scope lets see them.
    # shellcheck disable=SC2034
    local -A RD_PUBLIC_CI_RUNS=() RD_PUBLIC_CI_JOBS=() started=()
    # shellcheck disable=SC2034
    local -A RD_PUBLIC_CI_NO_RUNNER=() RD_PUBLIC_CI_ATTEMPT=() RD_PUBLIC_CI_RERUN_DUE=() RD_PUBLIC_CI_RERUN_COUNT=()
    local -A RD_PUBLIC_CI_RERUN_SINCE=()
    local RD_PUBLIC_CI_RED=""
    for id in "${@:5}"; do started[$id]=1; done
    [[ -z "$event" ]] || filter=(--event "$event")
    echo "waiting for the CI of $PUBLIC_REPO on $branch at ${sha:0:12} (for as long as it runs)"
    now="$(rd_public_ci_now)"
    deadline=$(( now + PUBLIC_CI_TIMEOUT ))
    ceiling=$(( now + PUBLIC_CI_CEILING ))
    while :; do
        ! rd_public_ci_stopped || return 1
        local -A fresh=() final=()
        found=0
        unread=0
        if [[ "$listing" -eq 1 || "$confirming" -eq 1 ]]; then
            listed="$(gh run list --repo "$PUBLIC_REPO" --branch "$branch" --commit "$sha" "${filter[@]}" \
                --json databaseId,status,conclusion,name,url --jq ".[] | $RD_PUBLIC_CI_RUN_JQ" \
                2> /dev/null < /dev/null)" || listed=""
            while read -r id rest; do
                (( ${id:-0} > after )) || continue
                listing=0
                [[ -z "${RD_PUBLIC_CI_RUNS[$id]:-}" ]] || continue
                rd_public_ci_note "$id $rest"
                fresh[$id]=1
                found=1
                seen=1
            done <<< "$listed"
        fi
        for id in $(printf '%s\n' "${!RD_PUBLIC_CI_RUNS[@]}" "${!started[@]}" | sort -nu); do
            if [[ -z "${fresh[$id]:-}" ]]; then
                line="$(rd_public_ci_view "$id" databaseId,status,conclusion,name,url "$RD_PUBLIC_CI_RUN_JQ")" || line=""
                [[ "$line" == "$id "* ]] || { unread=1; continue; }
                rd_public_ci_note "$line"
                seen=1
            fi
            unset "started[$id]" # left in it: only the ids GitHub never answered for
        done
        for id in "${!RD_PUBLIC_CI_RUNS[@]}"; do ! rd_public_ci_jobs "$id" || final[$id]=1; done
        runs="$(printf '%s\n' "${RD_PUBLIC_CI_RUNS[@]}" | sed '/^$/d' | sort -n)"
        # A failed job, or a run that ended other than green without one (a startup failure, a
        # cancellation), ends the wait: the tag or the merge is held either way. Not one that is short
        # of a runner alone.
        missing=" ${!RD_PUBLIC_CI_NO_RUNNER[*]} "
        [[ -n "$RD_PUBLIC_CI_RED" ]] || RD_PUBLIC_CI_RED="$(awk -v missing="$missing" 'index(missing, " " $1 " ") == 0 && $2 == "completed" && $3 !~ /^(success|skipped|neutral)$/ {
            conclusion = $3; url = $4; $1 = $2 = $3 = $4 = ""; sub(/^ +/, "")
            print "run " $0 ": " conclusion " (" url ")"; exit }' <<< "$runs")"
        if [[ -n "$RD_PUBLIC_CI_RED" ]]; then
            rd_public_ci_runs_text <<< "$runs"
            echo "the public CI is red: $RD_PUBLIC_CI_RED; the wait ends here, the other runs go on" >&2
            echo "read the failures with: scripts/ci-log.sh <run or job url>" >&2
            [[ "$PUBLIC_CI_RERUNS" -ne 0 || ${#RD_PUBLIC_CI_NO_RUNNER[@]} -eq 0 ]] || rd_public_ci_no_runner_hint
            return 1
        fi
        for id in "${!RD_PUBLIC_CI_NO_RUNNER[@]}"; do
            rd_public_ci_rerun "$id" "${final[$id]:-0}" || return "$RD_PUBLIC_CI_NO_RUNNER_EXIT"
        done
        if [[ "$missing" == "  " && -n "$runs" && ${#started[@]} -eq 0 ]] && ! awk '$2 != "completed" { found = 1 } END { exit !found }' <<< "$runs"; then
            [[ "$confirming" -eq 0 || "$found" -eq 1 || "$unread" -eq 1 ]] || break
            # Every run completed for the first time: read once more, at once.
            if [[ "$confirming" -eq 0 ]]; then confirming=1; continue; fi
        else
            confirming=0
        fi
        now="$(rd_public_ci_now)"
        if [[ "$seen" -eq 0 ]] && (( now >= deadline )); then
            echo "no CI run appeared within ${PUBLIC_CI_TIMEOUT}s on $branch" >&2
            return 1
        fi
        if (( now >= ceiling )); then
            echo "the public CI did not finish within ${PUBLIC_CI_CEILING}s on $branch" >&2
            [[ -z "$runs" ]] || rd_public_ci_runs_text <<< "$runs" >&2
            [[ ${#started[@]} -eq 0 ]] || echo "never answered for: run ${!started[*]}" >&2
            return 1
        fi
        if [[ "$seen" -eq 0 && "$waiting_said" -eq 0 ]]; then
            echo "  $(date +%H:%M:%S) no run for ${sha:0:12} yet"
            waiting_said=1
        fi
        sleep "$PUBLIC_CI_POLL"
    done

    # Every run completed, none red: a red one ended the wait above.
    rd_public_ci_runs_text <<< "$runs"
    echo "the public CI is green on ${sha:0:12}"
}

# Deletes branch $1 from the public repository and from the local clone.
rd_public_ci_delete() {
    git -C "$PUBLIC_DIR" push origin --delete "$1" || return 1
    # Before the first release the clone has no main to return to and still stands on the
    # branch; its local ref then simply stays until the next export.
    git -C "$PUBLIC_DIR" branch -D "$1" > /dev/null 2>&1 || true
    echo "$1 deleted"
}
