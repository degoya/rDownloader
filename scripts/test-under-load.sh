#!/usr/bin/env bash
#
# One test, many times, on a few busy cores (RD-1580-07): what a GitHub runner is and this
# machine is not. A test that reads a state once, right after the signal it waited for, passes
# here on 32 idle cores and fails on a runner's four busy ones, because the reader that the
# signal wakes takes the core of the process that was about to finish. On 2026-12-12 two such
# tests went from 0 red runs of 50 on the idle machine to 6 and 7 of 100 this way.
#
#   scripts/test-under-load.sh -p rd-files --lib process_tree::tests::a_kill_ends_the_child_the_program_started
#   scripts/test-under-load.sh -p rd-api --test intake -n 200 torrent::auto_remove_takes_the_torrent_out_of_the_session
#   scripts/test-under-load.sh -n 50 -- ./a-command --that --may-fail
#
# The test runs alone in its process, as under nextest, on CPUS cores that as many busy loops
# keep occupied; a red first try is run once more at once, as CI's one retry does. The closing
# line says how many first tries were red and how many of those were red again, and the first
# lines of each distinct failure follow. Exit 0 when no run was red, 1 otherwise.
#
#   -p <package>      the crate; with --lib (default) or --test <binary>, as for cargo nextest
#   -n <runs>         how many runs (default 100)
#   -c <cpus>         how many cores the test and the load share (default 4, a hosted runner's)
#   --idle            the same cores without the busy loops: the comparison
#   -- <command...>   instead of a test: any command, run from the current directory
#
# Linux only (taskset). It builds the test binary under the build lock like every heavy script,
# so never wrap it in flock; the form with `--` builds nothing and takes no lock.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() {
    sed -n '3,25p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

command_mode=0
for argument in "$@"; do
    [[ "$argument" != "--" ]] || command_mode=1
done
if [[ "$command_mode" -eq 0 ]]; then
    # shellcheck source=lib/lock.sh
    source "$ROOT/scripts/lib/lock.sh"
    rd_take_lock "$@"
fi
# shellcheck source=lib/jobs.sh
source "$ROOT/scripts/lib/jobs.sh"

package="" kind=(--lib) runs=100 cpus=4 idle=0 name="" command=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        -p) package="${2:?-p needs a crate}"; shift 2 ;;
        --lib) kind=(--lib); shift ;;
        --test) kind=(--test "${2:?--test needs a binary}"); shift 2 ;;
        -n) runs="${2:?-n needs a number}"; shift 2 ;;
        -c) cpus="${2:?-c needs a number}"; shift 2 ;;
        --idle) idle=1; shift ;;
        --) shift; command=("$@"); break ;;
        -h | --help) usage ;;
        -*) echo "unknown option: $1" >&2; usage ;;
        *) [[ -z "$name" ]] || usage; name="$1"; shift ;;
    esac
done
[[ "$runs" =~ ^[1-9][0-9]*$ && "$cpus" =~ ^[1-9][0-9]*$ ]] || usage
command -v taskset > /dev/null || { echo "taskset is missing: this script runs on Linux only" >&2; exit 2; }

# The last CPUS cores this process may use: the first ones are where everything else lands.
mapfile -t allowed < <(taskset -cp $$ | sed 's/.*: //' | tr ',' '\n' \
    | while IFS=- read -r from to; do seq "$from" "${to:-$from}"; done)
if [[ "${#allowed[@]}" -lt "$cpus" ]]; then
    echo "$cpus cores asked for, ${#allowed[@]} allowed here" >&2
    exit 2
fi
set="$(IFS=,; echo "${allowed[*]: -$cpus}")"

if [[ "${#command[@]}" -eq 0 ]]; then
    [[ -n "$package" && -n "$name" ]] || usage
    cd "$ROOT"
    rd_export_target_dir
    listing="$(cargo nextest list --build-jobs "$JOBS" -p "$package" "${kind[@]}" --message-format json)"
    read -r binary cwd < <(python3 -c '
import json, sys
for line in sys.stdin:
    if line.startswith("{"):
        for suite in json.loads(line).get("rust-suites", {}).values():
            if sys.argv[1] in suite["testcases"]:
                print(suite["binary-path"], suite["cwd"])
                sys.exit(0)
' "$name" <<< "$listing") || true
    if [[ -z "${binary:-}" ]]; then
        echo "no test named exactly '$name' in $package ${kind[*]}" >&2
        exit 2
    fi
    command=("$binary" --exact "$name")
    cd "$cwd"
    label="$package $name"
else
    label="${command[*]}"
fi

burners=()
stop_load() {
    local pid
    for pid in "${burners[@]}"; do kill "$pid" 2> /dev/null || true; done
    rm -rf "$scratch"
}
scratch="$(mktemp -d)"
trap stop_load EXIT
if [[ "$idle" -eq 0 ]]; then
    for _ in $(seq "$cpus"); do
        taskset -c "$set" sh -c 'while :; do :; done' &
        burners+=($!)
    done
fi

red=0 again=0
for _ in $(seq "$runs"); do
    if ! taskset -c "$set" "${command[@]}" > "$scratch/out" 2>&1; then
        red=$((red + 1))
        # The panic and its message; a command that is no test: its last line.
        { grep -a -m 1 -A 1 'panicked at' "$scratch/out" || tail -n 1 "$scratch/out"; } \
            | sed -E 's/[0-9]{3,}/N/g' | paste -sd '|' >> "$scratch/failures"
        taskset -c "$set" "${command[@]}" > /dev/null 2>&1 || again=$((again + 1))
    fi
done

load="$cpus busy cores"
[[ "$idle" -eq 0 ]] || load="$cpus idle cores"
echo "==> $label on $load (CPUs $set): first try red $red of $runs, red again on the retry $again"
if [[ -s "$scratch/failures" ]]; then
    sort "$scratch/failures" | uniq -c | sort -rn | head -5 | sed 's/|/\n            /g'
fi
[[ "$red" -eq 0 ]]
