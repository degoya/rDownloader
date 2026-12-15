# shellcheck shell=bash
#
# A few heavy jobs at a time on this machine, as code rather than as a sentence somebody has to
# remember: cargo runs side by side without a bound are how a machine goes into swap.
#
# Usage, at the top of a script that builds, tests, lints or packages, after ROOT is known and
# BEFORE the script changes directory or parses its arguments:
#
#     source "$ROOT/scripts/lib/lock.sh"
#     rc_take_lock "$@"
#
# The machine has RC_BUILD_SLOTS build slots, each a lock file: slot 1 is RC_LOCK_FILE, the
# others carry their number (/tmp/rc-build.lock, /tmp/rc-build-2.lock, /tmp/rc-build-3.lock).
# The function takes the first free one without waiting (`flock -n`), in that order, and when all
# are taken it looks again every second. Slot 1 is the file the one-lock version of this library
# used, so a checkout that still has that version shares slot 1 with everybody and stays out of
# the other slots; nothing has to change everywhere at once.
#
# The slot is held by this shell, which re-runs the script as a child and exits with its code,
# so the lock lives exactly as long as that process does and is released even on a kill -9. The
# child gets the lock's descriptor closed: with it the script would inherit the lock, and so
# would every daemon it starts - the sccache server outlives the run and would hold the slot
# until it exits.
#
# Never wrap a script that sources this file in `flock` yourself: with an outer lock on slot 1
# the run takes another slot, and the bound on the machine is gone; where there is one slot it
# deadlocks until RC_LOCK_WAIT runs out.
#
# Every checkout builds in its own target/ (cargo's default), so a worktree never links another
# checkout's rlib; two runs in ONE checkout still wait for each other on cargo's own lock.
#
# Nothing here names a project: a repository that shares the machine copies this file as it is
# and shares the slots through the same file names.
#
# Environment:
#   RC_BUILD_SLOTS  how many heavy runs the machine carries at once (default 3, measured on
#                   2026-12-14: a cold build of a workspace holds 5 to 6 GiB)
#   RC_LOCK_FILE    the lock of slot 1 (default /tmp/rc-build.lock); slot n is the same name with
#                   `-n` before a closing `.lock`, or at its end
#   RC_LOCK_WAIT    seconds to wait for a slot, then for memory, before giving up (default
#                   7200); a run that gives up exits 199 (slot) or 198 (memory)
#   RC_MIN_FREE_MB  MiB of MemAvailable a run waits for once it holds a slot (default 6144;
#                   0 switches the gate off)
#   RC_NO_LOCK=1    run without a slot (say why in the log you keep)
#   RC_LOCK_HELD    set by this function for the re-run to the PID of the shell that holds the
#                   slot, and RC_LOCK_SLOT to the slot's file, so a chain (a packaging script
#                   calling another locked script) holds ONE slot and does not take a second.
#                   Trusted only while that PID is one of the caller's ancestors and the slot is
#                   held: a process that merely inherited the variables (a daemon the run
#                   started, a stale export) takes a slot like any other
#   RC_NO_SCCACHE=1 do not put sccache in front of rustc even where it is installed or a cargo
#                   config names it (`build.rustc-wrapper`): exports an empty RUSTC_WRAPPER
#   SCCACHE_CACHE_SIZE  the cache's ceiling (default 40G), read only by an sccache server this
#                   run starts; a server already running keeps its size. The size that always
#                   holds is `[cache.disk] size` in ~/.config/sccache/config

# Resolved while this file is sourced, which is before the caller does its `cd "$ROOT"`; after
# that a relative "$0" would no longer name the script.
RC_LOCK_SELF="$0"
case "$RC_LOCK_SELF" in
    /*) ;;
    *) RC_LOCK_SELF="$PWD/$RC_LOCK_SELF" ;;
esac

# Waits while less than RC_MIN_FREE_MB of memory is available, so a heavy run does not start into
# a machine that is already short. The lock only keeps these scripts apart; the load that fills
# memory may come from anywhere (an IDE, a browser, another project's build). MemAvailable is the
# kernel's estimate of what can be had without swapping. A system without /proc/meminfo (macOS)
# is not gated.
rc_wait_for_memory() {
    local minimum="${RC_MIN_FREE_MB:-6144}" limit="${RC_LOCK_WAIT:-7200}" available waited=0
    if [[ ! "$minimum" =~ ^(0|[1-9][0-9]*)$ ]]; then
        echo "RC_MIN_FREE_MB must be a whole number of MiB, not '$minimum'" >&2
        exit 2
    fi
    [[ "$minimum" -eq 0 || ! -r /proc/meminfo ]] && return 0
    while :; do
        available="$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)"
        [[ -z "$available" || "$available" -ge "$minimum" ]] && return 0
        if [[ "$waited" -ge "$limit" ]]; then
            echo "!! gave up after ${waited}s waiting for memory: ${available} MiB available," >&2
            echo "   RC_MIN_FREE_MB=${minimum} wanted; nothing was run." >&2
            exit 198
        fi
        if (( waited % 30 == 0 )); then
            echo "==> waiting for memory: ${available} MiB available, ${minimum} MiB wanted (RC_MIN_FREE_MB)"
        fi
        sleep 5
        waited=$((waited + 5))
    done
}

# Puts sccache in front of rustc when it is installed, so a worktree's first build is served from
# the cache instead of compiled again. sccache cannot cache incremental output, so
# CARGO_INCREMENTAL=0 comes with it. A RUSTC_WRAPPER the caller already set is theirs.
# RC_NO_SCCACHE=1 exports an empty RUSTC_WRAPPER instead: cargo reads an empty one as "no
# wrapper", over a `build.rustc-wrapper` in ~/.cargo/config.toml, which unset would still put
# sccache in front (RC-120-36).
rc_use_sccache() {
    [[ -n "${RUSTC_WRAPPER:-}" ]] && return 0
    if [[ "${RC_NO_SCCACHE:-0}" = 1 ]]; then
        export RUSTC_WRAPPER=
        return 0
    fi
    local sccache
    sccache="$(command -v sccache 2> /dev/null)" || return 0
    export RUSTC_WRAPPER="$sccache"
    export CARGO_INCREMENTAL=0
    export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-40G}"
    echo "==> sccache in front of rustc ($sccache; a server this run starts has the ceiling $SCCACHE_CACHE_SIZE)"
}

# Whether PID $1 is an ancestor of this shell, read from /proc or, without it, from ps.
rc_lock_ancestor() {
    local want="$1" pid="$$" parent
    while [[ "$pid" =~ ^[0-9]+$ && "$pid" -gt 1 ]]; do
        if [[ -r "/proc/$pid/status" ]]; then
            parent="$(awk '/^PPid:/ { print $2 }' "/proc/$pid/status" 2> /dev/null)"
        else
            parent="$(ps -o ppid= -p "$pid" 2> /dev/null | tr -d ' ')"
        fi
        [[ "$parent" == "$want" ]] && return 0
        pid="$parent"
    done
    return 1
}

# The lock file of build slot $1.
rc_lock_slot_file() {
    local base="${RC_LOCK_FILE:-/tmp/rc-build.lock}"
    if [[ "$1" -eq 1 ]]; then
        echo "$base"
    elif [[ "$base" == *.lock ]]; then
        echo "${base%.lock}-$1.lock"
    else
        echo "$base-$1"
    fi
}

rc_take_lock() {
    local slots="${RC_BUILD_SLOTS:-3}" limit="${RC_LOCK_WAIT:-7200}" status=0 waited=0
    local slot file fd
    if [[ ! "$slots" =~ ^[1-9][0-9]*$ ]]; then
        echo "RC_BUILD_SLOTS must be a positive whole number, not '$slots'" >&2
        exit 2
    fi
    if [[ ! "$limit" =~ ^(0|[1-9][0-9]*)$ ]]; then
        echo "RC_LOCK_WAIT must be a whole number of seconds, not '$limit'" >&2
        exit 2
    fi
    # The re-run child, and every locked script it calls, arrives here with the slot held by an
    # ancestor: the memory gate belongs inside the slot, so a run that got in first cannot take
    # what was seen.
    if [[ -n "${RC_LOCK_HELD:-}" ]]; then
        file="${RC_LOCK_SLOT:-$(rc_lock_slot_file 1)}"
        # PID 1 is everyone's ancestor, so the old value `1` never counts.
        if [[ "$RC_LOCK_HELD" =~ ^[1-9][0-9]*$ && "$RC_LOCK_HELD" -gt 1 ]] \
            && rc_lock_ancestor "$RC_LOCK_HELD" \
            && ! flock -n "$file" true 2> /dev/null; then
            rc_wait_for_memory
            rc_use_sccache
            return 0
        fi
        echo "note: RC_LOCK_HELD=$RC_LOCK_HELD is no caller holding $file; taking a slot" >&2
        unset RC_LOCK_HELD RC_LOCK_SLOT
    fi
    if [[ "${RC_NO_LOCK:-0}" = 1 ]] || ! command -v flock > /dev/null 2>&1; then
        [[ "${RC_NO_LOCK:-0}" = 1 ]] || echo "note: flock is not installed, so this run is not serialised" >&2
        rc_wait_for_memory
        rc_use_sccache
        return 0
    fi

    while :; do
        for ((slot = 1; slot <= slots; slot++)); do
            file="$(rc_lock_slot_file "$slot")"
            # Opened for reading, as flock(1) does: a lock file another user made is taken too.
            [[ -e "$file" ]] || : >> "$file"
            exec {fd}< "$file"
            if flock -n "$fd"; then
                echo "==> build slot $slot of $slots ($file)" >&2
                RC_LOCK_HELD=$$ RC_LOCK_SLOT="$file" "$RC_LOCK_SELF" "$@" {fd}<&- || status=$?
                exit "$status"
            fi
            exec {fd}<&-
        done
        # 199 is this library's code for a run that never started, apart from the script's own.
        if [[ "$waited" -ge "$limit" ]]; then
            echo "!! gave up after ${waited}s waiting for one of $slots build slots; nothing was run." >&2
            echo "   diagnose with: fuser -v $(rc_lock_slot_file 1) (and the slots after it)" >&2
            exit 199
        fi
        # So a run that sits still says why.
        if (( waited % 300 == 0 )); then
            echo "==> waiting for a build slot: all $slots are taken (slot 1 is $(rc_lock_slot_file 1))"
        fi
        sleep 1
        waited=$((waited + 1))
    done
}
