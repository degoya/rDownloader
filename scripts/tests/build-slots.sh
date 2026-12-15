#!/usr/bin/env bash
#
# Taken over from rCommander with the library it tests (RD-1580-23): scripts/tests/lock.sh at
# rCommander's commit 8bc3a3d8f (RC-120-58). Changed here are this paragraph, the path of the
# library (scripts/lib/build-slots.sh, there scripts/lib/lock.sh) and the name the result is
# reported under.
#
# scripts/lib/build-slots.sh through a small locked script in a temp directory, on lock files of its
# own. With one slot: the re-run runs the script under the lock with its arguments and exit code;
# a chain (the locked script starting itself again) holds one lock and does not deadlock; a run
# that cannot get the lock gives up with 199, one that cannot get the memory with 198; and
# RC_LOCK_HELD is trusted only from an ancestor that holds the lock - a stale `1`, a live PID
# that is no ancestor, or an ancestor while the lock is free all take the lock like any other
# run. With three slots (RC-120-58): the first free one is taken in order, a chain stays in its
# slot, a run waits only when all are taken, and a script's own exit 199 is not run again.
# RC_NO_SCCACHE=1 exports an empty RUSTC_WRAPPER, so a `build.rustc-wrapper` in a cargo config
# cannot put sccache back in front of rustc (RC-120-36).
#
# bash and flock (util-linux); some seconds, most of them the one-second waits. check.sh
# --preflight runs it.
#
#   scripts/tests/build-slots.sh
# shellcheck disable=SC2016  # the conditions are single-quoted on purpose: expect_true evaluates them
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
holder=""
holders=()
release_holder() {
    local child one
    for one in $holder "${holders[@]}"; do
        for child in $(ps -o pid= --ppid "$one" 2> /dev/null); do kill "$child" 2> /dev/null || true; done
        kill "$one" 2> /dev/null || true
        wait "$one" 2> /dev/null || true
    done
    holder=""
    holders=()
}
# Holds the lock file $1 in the background until release_holder, and returns once it is held.
hold() {
    flock -o "$1" sleep 30 &
    holders+=($!)
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        flock -n "$1" true 2> /dev/null || break
        sleep 0.1
    done
}
trap 'release_holder; rm -rf "$SCRATCH"' EXIT

# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

if ! command -v flock > /dev/null 2>&1; then
    echo "skip: flock is not installed"
    finish_tests build-slots
    exit 0
fi

unset RC_LOCK_HELD RC_NO_LOCK RUSTC_WRAPPER
export RC_LOCK_FILE="$SCRATCH/build.lock" RC_MIN_FREE_MB=0 RC_NO_SCCACHE=1 RC_LOCK_WAIT=2
export RC_BUILD_SLOTS=1
SLOT2="$SCRATCH/build-2.lock"
SLOT3="$SCRATCH/build-3.lock"
LOCKED="$SCRATCH/locked.sh"
cat > "$LOCKED" <<EOF
#!/usr/bin/env bash
set -euo pipefail
source "$ROOT/scripts/lib/build-slots.sh"
rc_take_lock "\$@"
if flock -n "\$RC_LOCK_FILE" true; then echo "lock: free"; else echo "lock: held"; fi
echo "args: \$# [\${1:-}]"
echo "slot: \${RC_LOCK_SLOT:-none}"
echo run >> "$SCRATCH/runs"
bash -c 'echo "wrapper: [\${RUSTC_WRAPPER-unset}]"'
case "\${1:-}" in
    chain) "\$0" inner ;;
    fail) exit 7 ;;
    gave-up) exit 199 ;;
esac
echo "done: \${1:-}"
EOF
chmod +x "$LOCKED"

run_status "$LOCKED" "a b" c
expect_status "a locked script runs" 0
expect_output "it runs under the lock" "lock: held"
expect_output "its arguments survive the re-exec" "args: 2 [a b]"
expect_output "RC_NO_SCCACHE=1 exports an empty RUSTC_WRAPPER" "wrapper: []"
RUSTC_WRAPPER=/bin/true run_status "$LOCKED"
expect_output "a RUSTC_WRAPPER the caller set is theirs" "wrapper: [/bin/true]"
run_status "$LOCKED" fail
expect_status "its exit code comes back" 7
run_status "$LOCKED" chain
expect_status "a chain does not deadlock" 0
expect_output "the inner script ran" "done: inner"
expect_true "the inner script did not wait" '! grep -qF "waiting for" <<< "$output"'

flock -o "$RC_LOCK_FILE" sleep 30 &
holder=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
    flock -n "$RC_LOCK_FILE" true 2> /dev/null || break
    sleep 0.1
done
RC_LOCK_WAIT=1 run_status "$LOCKED"
expect_status "a run that cannot get the lock gives up with 199" 199
expect_output "and says so" "gave up after 1s waiting for one of 1 build slots"
expect_output "after saying that it waits" "waiting for a build slot: all 1 are taken"
RC_LOCK_HELD=1 RC_LOCK_WAIT=1 run_status "$LOCKED"
expect_status "a stale RC_LOCK_HELD=1 does not skip the lock" 199
expect_output "and is named" "RC_LOCK_HELD=1 is no caller holding"
RC_LOCK_HELD="$holder" RC_LOCK_WAIT=1 run_status "$LOCKED"
expect_status "the PID of a holder that is no ancestor does not skip the lock" 199
release_holder

RC_LOCK_HELD=$$ run_status "$LOCKED"
expect_status "an ancestor while the lock is free: the run takes the lock" 0
expect_output "and runs under it" "lock: held"
expect_output "after saying why" "RC_LOCK_HELD=$$ is no caller holding"

RC_MIN_FREE_MB=lots run_status "$LOCKED"
expect_status "RC_MIN_FREE_MB that is no number is refused" 2
if [[ -r /proc/meminfo ]]; then
    RC_MIN_FREE_MB=999999999 RC_LOCK_WAIT=0 run_status "$LOCKED"
    expect_status "a run that cannot get the memory gives up with 198" 198
fi

# Three slots.
export RC_BUILD_SLOTS=3
run_status "$LOCKED"
expect_output "three slots, all free: slot 1, the old lock file" "slot: $RC_LOCK_FILE"
expect_output "and the run names its slot" "build slot 1 of 3 ($RC_LOCK_FILE)"
hold "$RC_LOCK_FILE"
run_status "$LOCKED" chain
expect_status "slot 1 taken: the run does not wait" 0
expect_output "it takes slot 2" "build slot 2 of 3 ($SLOT2)"
expect_output "and runs under it" "slot: $SLOT2"
expect_true "without waiting" '! grep -qF "waiting for" <<< "$output"'
expect "a chain stays in its slot" 1 "$(grep -cF "build slot" <<< "$output")"
expect_output "the inner script ran" "done: inner"
expect_true "slot 2 is free afterwards" 'flock -n "$SLOT2" true'
hold "$SLOT2"
run_status "$LOCKED"
expect_output "slots 1 and 2 taken: slot 3" "slot: $SLOT3"
hold "$SLOT3"
RC_LOCK_WAIT=1 run_status "$LOCKED"
expect_status "all three taken: the run gives up with 199" 199
expect_output "and names the number" "waiting for one of 3 build slots"
RC_BUILD_SLOTS=2 RC_LOCK_WAIT=0 run_status "$LOCKED"
expect_status "RC_BUILD_SLOTS=2 does not look at slot 3" 199
release_holder
hold "$SLOT2"
run_status "$LOCKED"
expect_output "a free slot before a taken one is the one taken" "slot: $RC_LOCK_FILE"
release_holder

: > "$SCRATCH/runs"
run_status "$LOCKED" gave-up
expect_status "a script's own exit 199 comes back" 199
expect "and the script ran once" 1 "$(wc -l < "$SCRATCH/runs" | tr -d ' ')"
RC_LOCK_FILE="$SCRATCH/plain" run_status "$LOCKED"
expect_true "a lock file without .lock gets the slot number at its end" '[[ -e "$SCRATCH/plain" ]]'
hold "$SCRATCH/plain"
RC_LOCK_FILE="$SCRATCH/plain" run_status "$LOCKED"
expect_output "as slot 2" "slot: $SCRATCH/plain-2"
release_holder
for bad in 0 three -1; do
    RC_BUILD_SLOTS="$bad" run_status "$LOCKED"
    expect_status "RC_BUILD_SLOTS=$bad is refused" 2
done
RC_LOCK_WAIT=soon run_status "$LOCKED"
expect_status "RC_LOCK_WAIT that is no number is refused" 2

finish_tests build-slots
