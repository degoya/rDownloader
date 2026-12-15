#!/usr/bin/env bash
#
# scripts/test-under-load.sh against stand-in commands (RD-1580-07): it counts red first tries and
# red retries, exits by them, keeps the command on the cores it names, loads those cores unless
# told not to, and leaves no busy loop behind. The form with `--` builds nothing.
#
#   scripts/tests/test-under-load.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

if ! command -v taskset > /dev/null; then
    echo "==> test-under-load: skipped, no taskset here"
    exit 0
fi
under_load="$ROOT/scripts/test-under-load.sh"
cores="$(nproc)"
[[ "$cores" -le 2 ]] || cores=2

run_status "$under_load" -n 3 -c "$cores" -- true
expect_status "a command that never fails: green" 0
expect_output "and says so" "first try red 0 of 3, red again on the retry 0"
expect_output "names the load" "on $cores busy cores"

run_status "$under_load" -n 3 -c "$cores" -- sh -c 'echo "panicked at src/x.rs:12345:5" >&2; echo "the reason"; echo more; exit 1'
expect_status "a command that always fails: red" 1
expect_output "every first try and every retry counted" "first try red 3 of 3, red again on the retry 3"
expect_output "the failure, its numbers folded, counted once" "3 panicked at src/x.rs:N:5"
expect_output "with the line after it, the message" "            the reason"
run_status "$under_load" -n 2 -c "$cores" -- sh -c 'echo noise; echo "no such file 4711"; exit 1'
expect_output "without a panic, the last line" "2 no such file N"

# Red on every odd call: each first try fails, each retry passes.
cat > "$SCRATCH/flip.sh" <<'FLIP'
#!/bin/sh
count=$(cat "$1" 2> /dev/null || echo 0)
echo $((count + 1)) > "$1"
[ $((count % 2)) -eq 1 ]
FLIP
chmod +x "$SCRATCH/flip.sh"
run_status "$under_load" -n 4 -c "$cores" -- "$SCRATCH/flip.sh" "$SCRATCH/count"
expect_status "a command the retry saves is still red" 1
expect_output "the retry counted apart" "first try red 4 of 4, red again on the retry 0"

# The command sees exactly the cores the closing line names, and with --idle nothing else runs.
# shellcheck disable=SC2016 # the inner shell expands them
run_status "$under_load" --idle -n 1 -c 1 -- sh -c 'taskset -cp $$ > "$0"' "$SCRATCH/affinity"
expect_status "--idle runs the command" 0
expect_output "and names the cores as idle" "on 1 idle cores"
named="$(sed -n 's/.*(CPUs \([0-9,]*\)).*/\1/p' <<< "$output")"
expect "the command is bound to the cores named" "$named" "$(sed 's/.*: //' "$SCRATCH/affinity")"

# shellcheck disable=SC2016
run_status "$under_load" -n 1 -c 1 -- sh -c 'ps -o pid= --ppid "$PPID" > "$0"' "$SCRATCH/children"
expect "one busy loop per core beside the command" 2 "$(wc -l < "$SCRATCH/children" | tr -d ' ')"
alive=0
while read -r pid; do
    if kill -0 "$pid" 2> /dev/null; then alive=$((alive + 1)); fi
done < "$SCRATCH/children"
expect "no busy loop outlives the run" 0 "$alive"

run_status "$under_load" -n 1 -c 99999 -- true
expect_status "more cores than there are: refused" 2
run_status "$under_load" -n 0 -- true
expect_status "no runs: usage" 2

finish_tests "test-under-load"
