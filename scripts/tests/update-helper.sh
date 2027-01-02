#!/usr/bin/env bash
#
# docker/update-helper with a stand-in for Docker: what a note has to look like, what the helper
# refuses, each way an update can end, and that the daily run and the button never overlap.
#
# The helper is a copy with shorter waits; everything else is the script as people get it. Under
# dash and, where the machine has it, BusyBox's shell and tools, which is what a NAS brings.
#
#   scripts/tests/update-helper.sh
# shellcheck disable=SC2016  # expressions for expect_true, and scripts written to files
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
for tool in flock timeout; do
    command -v "$tool" > /dev/null || { echo "skipped: no $tool on this machine"; exit 0; }
done
SCRATCH="$(readlink -f "$(mktemp -d)")"
trap 'rm -rf "$SCRATCH"' EXIT

# A fresh installation: 1.77.0 runs, the registry has 1.78.0 with the same database.
fresh() {
    rm -rf "${SCRATCH:?}"/*
    chmod 755 "$SCRATCH"
    mkdir -p "$SCRATCH/helper" "$SCRATCH/app/config" "$SCRATCH/docker"/{refs,registry,images,container,volumes}
    export BASE="$SCRATCH/helper"
    export FAKE_DOCKER="$SCRATCH/docker"
    cat "$ROOT"/docker/update-helper/*.sh | sed -E 's/^LOCK_WAIT=[0-9]+/LOCK_WAIT=2/; s/^RUN_LIMIT=[0-9]+/RUN_LIMIT=2/
        s/^HEALTH_LIMIT=[0-9]+/HEALTH_LIMIT=1/; s/^POLL=[0-9]+/POLL=1/; s/^BEAT=[0-9]+/BEAT=1/' > "$BASE/helper.sh"
    chmod 755 "$BASE/helper.sh"
    printf 'services: {}\n' > "$SCRATCH/app/compose.yml"
    printf 'PUID=1000\n' > "$SCRATCH/app/.env"
    chmod 755 "$SCRATCH/app"
    chmod 644 "$SCRATCH/app/compose.yml" "$SCRATCH/app/.env"
    image old 1.77.0 0170
    image new 1.78.0 0170
    printf old > "$FAKE_DOCKER/refs/rdownloader_latest"
    printf new > "$FAKE_DOCKER/registry/rdownloader_latest"
    printf old > "$FAKE_DOCKER/container/image"
    reference rdownloader:latest
    printf '%s' "$SCRATCH/app/compose.yml" > "$FAKE_DOCKER/container/files"
    printf '%s' "$SCRATCH/app" > "$FAKE_DOCKER/container/folder"
    printf 'hash1\n' | tee "$FAKE_DOCKER/container/compose_hash" > "$FAKE_DOCKER/container/hash"
    mounts "$SCRATCH/app/config"
    : > "$FAKE_DOCKER/calls"
    configure MODE=compose
    helper setup > /dev/null
}
image() {
    printf '%s' "$2" > "$FAKE_DOCKER/images/$1.version"
    printf '%s' "$3" > "$FAKE_DOCKER/images/$1.schema"
}
reference() { printf '%s\n' "$1" > "$FAKE_DOCKER/container/reference"; }
mounts() {
    printf 'true|/config||%s\ntrue|/update/request||%s\nfalse|/update/status||%s\n' \
        "$1" "$BASE/request" "$BASE/status" > "$FAKE_DOCKER/container/mounts"
}
configure() {
    printf '%s\n' "DOCKER=$ROOT/scripts/tests/fixtures/update-helper/docker" "$@" > "$BASE/helper.conf"
    chmod 600 "$BASE/helper.conf"
}
RUNNER=(sh)
helper() { "${RUNNER[@]}" "$BASE/helper.sh" "$@"; }

serial=0
# Leaves the note rDownloader writes: a version, and optionally its time and its id.
ask() {
    serial=$((serial + 1))
    printf 'id=%s\nat=%s\nversion=%s\n' "${3:-$(printf '%032x' "$serial")}" "${2:-$(date +%s)}" "$1" \
        > "$BASE/request/update"
}
state() { sed -n 's/^state=//p; s/^reason=//p' "$BASE/status/run" 2> /dev/null | paste -sd ' ' | sed 's/ $//'; }
blocked() { sed -n 's/^blocked=//p' "$BASE/status/helper"; }
calls() { cat "$FAKE_DOCKER/calls"; }
# One round, and the state it leaves.
round() { local name="$1" expected="$2"; helper run; expect "$name" "$expected" "$(state)"; }

part_note() {
    fresh
    helper run
    expect "ready, and nothing done without a note" "" "$(blocked)$(state)$(calls)"
    ask 1.78.0
    round "an update" "done"
    expect "it kept the old image, and touched the one service" "tag old rdownloader-previous:kept
up new" "$(calls | grep -v ' pull ')"
    expect "the note is gone" "" "$(ls "$BASE/request")"
    expect "and the next one has to wait" "rate_limit" "$(blocked)"
    ask 1.79.0
    round "one that comes anyway is refused" "refused rate_limit"

    # --- the note ---
    fresh
    ask 1.77.0; round "the version that runs" "refused not_newer"
    ask 1.76.9; round "an older one" "refused not_newer"
    ask 1.77.0-beta.3; round "a beta of the version that runs" "refused not_newer"
    ask 1.78.0 "$(($(date +%s) - 700))"; round "a note from before" "refused expired"
    ask 1.78.0 "$(($(date +%s) + 700))"; round "a note from tomorrow" "refused expired"
    ask 1.77.0 "" "$(printf '%032d' 7)"; helper run
    ask 1.78.0 "" "$(printf '%032d' 7)"; round "an id used before" "refused replayed"
    local bad
    for bad in '1.78.0; touch /tmp/x' '$(id)' '1.78' '' 'latest' '../1.78.0' '1.78.0 '; do
        ask "$bad"; round "not a version: '$bad'" "refused bad_request"
    done
    ask 1.78.0; echo "command=x" >> "$BASE/request/update"; round "a fourth line" "refused bad_request"
    ask 1.78.0; head -c 2000 /dev/zero >> "$BASE/request/update"; round "too long" "refused bad_request"
    printf 'version=1.78.0\n' > "$BASE/request/update"; round "a line alone" "refused bad_request"
    ask 1.78.0; mv "$BASE/request/update" "$SCRATCH/real"; ln -s "$SCRATCH/real" "$BASE/request/update"
    round "a link" "refused bad_request"
    expect_true "whose target stays" '[[ -s $SCRATCH/real && ! -L $BASE/request/update ]]'
    mkfifo "$BASE/request/update"; round "a pipe, which would never end" "refused bad_request"
    # A folder stays where it is: whoever still holds it open could put a link into the way of
    # anything that moves or empties it.
    mkdir "$BASE/request/update"; touch "$BASE/request/update/inside"; round "a folder" "refused bad_request"
    expect_true "which is neither moved nor emptied" '[[ -e $BASE/request/update/inside && ! -e $BASE/private/note ]]'
    rm -r "$BASE/request/update"
    ask 1.77.0; round "and the next note is read as ever" "refused not_newer"
    expect "none of them reached Docker" "" "$(calls)"

}

# The image of the update before: removed after the next one that worked, and nothing else.
part_old_images() {
    # 1.76.0 is the one kept; `keeps` makes an update and says what was removed.
    kept() { fresh; image older 1.76.0 0170; printf older > "$FAKE_DOCKER/refs/rdownloader-previous_kept"; }
    removed() { calls | sed -n 's/^remove //p' | paste -sd ' '; }
    kept; ask 1.78.0; round "an update" "done"
    expect "removes the image kept before" older "$(removed)"
    expect "and keeps the one it replaced" old "$(cat "$FAKE_DOCKER/refs/rdownloader-previous_kept")"
    fresh; ask 1.78.0; round "the first update" "done"
    expect "has none to remove" "" "$(removed)"
    kept; printf old > "$FAKE_DOCKER/refs/rdownloader-previous_kept"
    ask 1.78.0; round "the kept one is the one that ran" "done"
    expect "it stays" "" "$(removed)"
    kept; printf older > "$FAKE_DOCKER/refs/rdownloader_1.76.0"
    ask 1.78.0; round "somebody gave it a name" "done"
    expect "it stays as well" "" "$(removed)"
    kept; mkdir "$FAKE_DOCKER/users"; touch "$FAKE_DOCKER/users/older"
    ask 1.78.0; round "another container was made from it" "done"
    expect "it stays, too" "" "$(removed)"
    kept; touch "$FAKE_DOCKER/remove-fails"
    ask 1.78.0; round "Docker does not want to remove it: the update is done all the same" "done"
    expect_true "and the log says so" 'grep -q "left older" "$BASE/private/log"'
    kept; configure MODE=compose REMOVE_OLD=no
    ask 1.78.0; round "switched off" "done"
    expect "nothing is removed" "" "$(removed)"
    configure MODE=compose REMOVE_OLD=maybe; run_status helper check
    expect_status "the setting is yes or no" 1

    kept; touch "$FAKE_DOCKER/images/new.sick"
    ask 1.78.0; round "an update that failed" "rolled_back not_healthy"
    expect "removes nothing" "" "$(removed)"
    rm "$FAKE_DOCKER/images/new.sick" "$BASE/private/runs" "$BASE/private/failed"
    ask 1.78.0; round "the next one that works" "done"
    expect "removes it then" older "$(removed)"
    kept; touch "$FAKE_DOCKER/images/new.sick"; image new 1.78.0 0171
    ask 1.78.0; round "one that seems to fail" "failed schema_changed"
    expect "removes nothing either" "" "$(removed)"
    rm "$FAKE_DOCKER/images/new.sick"; round "and only took longer" "done"
    expect "removes it once it is done" older "$(removed)"
}

# How an update can go wrong.
part_failures() {
    fresh; touch "$FAKE_DOCKER/pull-fails"
    ask 1.78.0; round "the image cannot be loaded" "failed pull_failed"
    expect "and the container was left alone" old "$(cat "$FAKE_DOCKER/container/image")"
    fresh; ask 1.79.0; round "the image is not out yet" "failed not_published"
    expect "and the container was left alone as well" old "$(cat "$FAKE_DOCKER/container/image")"
    fresh; reference rdownloader:1.77.0; cp "$FAKE_DOCKER/refs/rdownloader_latest" "$FAKE_DOCKER/registry/rdownloader_1.77.0"
    ask 1.78.0; round "the Compose file names a fixed version" "failed version_pinned"
    fresh; echo hash2 > "$FAKE_DOCKER/container/compose_hash"
    ask 1.78.0; round "the Compose file or a variable changed since the container was made" "failed compose_changed"
    expect "nothing was loaded" "" "$(calls)"
    fresh; touch "$FAKE_DOCKER/up-fails"
    ask 1.78.0; round "Docker refuses the new container, the old one runs on" "failed start_failed"
}

# The way back.
part_back() {
    fresh; touch "$FAKE_DOCKER/images/new.sick"
    ask 1.78.0; round "it does not start: the old one comes back" "rolled_back not_healthy"
    expect "from the kept image" old "$(cat "$FAKE_DOCKER/container/image")"
    rm "$BASE/private/runs"; ask 1.78.0; round "and is not tried again" "refused failed_before"
    fresh; touch "$FAKE_DOCKER/images/new.sick"; image new 1.79.0 0170
    ask 1.78.0; round "one newer than asked for does not start" "rolled_back not_healthy"
    rm "$BASE/private/runs"; ask 1.78.0; round "it is that one which is not tried again" "failed failed_before"
    fresh; touch "$FAKE_DOCKER/images/new.sick"; image new 1.78.0 0171
    ask 1.78.0; round "nor does it go back over a changed database" "failed schema_changed"
    expect "the new one stays" new "$(cat "$FAKE_DOCKER/container/image")"
    rm "$FAKE_DOCKER/images/new.sick"; round "one that only took longer is done after all" "done"
    fresh; touch "$FAKE_DOCKER/start-fails"; image new 1.78.0 0171
    ask 1.78.0; round "one that never started has changed no database: it goes back" "rolled_back start_failed"
    expect "to the kept image" old "$(cat "$FAKE_DOCKER/container/image")"
    fresh; touch "$FAKE_DOCKER/start-fails" "$FAKE_DOCKER/starts-late" "$FAKE_DOCKER/images/new.sick"; image new 1.78.0 0171
    ask 1.78.0; round "one that started after all may have: it stays" "failed schema_changed"
    fresh; touch "$FAKE_DOCKER/start-fails"; ask 1.78.0; helper run
    rm "$BASE/private/runs"; ask 1.78.0; round "one that never started is tried again, for nothing was wrong with it" "done"
    fresh; touch "$FAKE_DOCKER/images/new.sick"; image new 1.78.0 ""
    ask 1.78.0; round "nor over one it knows nothing about" "failed schema_changed"
    fresh; touch "$FAKE_DOCKER/images/new.sick" "$FAKE_DOCKER/images/old.sick"
    ask 1.78.0; round "the old one does not start either" "failed rollback_failed"

}

# A helper that stopped in the middle.
part_stopped() {
    fresh; ask 1.78.0; helper run; rm "$BASE/private/runs"
    flock -w 5 "$BASE/private/update.lock" true
    sed -i 's/^state=.*/state=running/' "$BASE/status/run"; touch "$BASE/private/running"
    round "interrupted, with the new version running" "done"
    printf old > "$FAKE_DOCKER/container/image"
    sed -i 's/^state=.*/state=running/' "$BASE/status/run"; touch "$BASE/private/running"
    round "interrupted, with the old one" "failed interrupted"

    printf old > "$FAKE_DOCKER/container/image"; rm -f "$BASE/private/runs"
    flock "$BASE/private/update.lock" sleep 4 &
    daily=$!
    sleep 0.2
    ask 1.78.0; "${RUNNER[@]}" "$BASE/helper.sh" run &
    waiter=$!
    for _ in $(seq 50); do [[ "$(state)" != waiting ]] || break; sleep 0.05; done
    kill -9 "$waiter" 2> /dev/null; wait "$waiter" 2> /dev/null || true
    wait "$daily"
    round "stopped while it waited" "failed interrupted"
    fresh; echo "$(($(date +%s) + 99999999))" > "$BASE/private/runs"
    helper run; expect "a clock that went back blocks nothing" "" "$(blocked)"

}

# Your own script, the daily run, and the clock.
part_daily() {
    fresh
    printf '#!/bin/sh\necho "secret $#"\nprintf new > "$FAKE_DOCKER/container/image"\n' > "$SCRATCH/app/update.sh"
    chmod 755 "$SCRATCH/app/update.sh"
    configure MODE=script "SCRIPT=$SCRATCH/app/update.sh"
    ask 1.78.0; round "your own script" "done"
    expect_true "is called without arguments, and what it says stays here" \
        'grep -q "secret 0" "$BASE/private/log" && ! grep -rq secret "$BASE/status"'
    printf old > "$FAKE_DOCKER/container/image"; rm "$BASE/private/runs"
    printf '#!/bin/sh\nexit 3\n' > "$SCRATCH/app/update.sh"
    ask 1.78.0; round "it fails" "failed script_failed"
    rm "$BASE/private/runs"; printf '#!/bin/sh\nexit 0\n' > "$SCRATCH/app/update.sh"
    ask 1.78.0; round "it changes nothing" "failed version_unchanged"
    rm "$BASE/private/runs"; printf '#!/bin/sh\nexec sleep 20\n' > "$SCRATCH/app/update.sh"
    ask 1.78.0; round "it does not end" "failed script_timeout"
    rm "$BASE/private/runs"
    flock "$BASE/private/update.lock" sleep 4 &
    daily=$!
    sleep 0.3
    ask 1.78.0; round "the daily run holds the lock" "refused busy"
    wait "$daily"
    flock "$BASE/private/update.lock" sh -c 'until grep -q state=waiting "$BASE/status/run"; do sleep 0.1; done; printf new > "$FAKE_DOCKER/container/image"' &
    daily=$!
    sleep 0.3
    ask 1.78.0; round "the daily run brings the version meanwhile" "done"
    wait "$daily"; printf old > "$FAKE_DOCKER/container/image"
    # The daily run without the lock is recognised by its command line.
    printf '#!/bin/sh\nwhile [ ! -e "$BASE/enough" ]; do sleep 0.2; done\n' > "$SCRATCH/app/update.sh"
    "$SCRATCH/app/update.sh" &
    daily=$!
    sleep 0.3
    ask 1.78.0; round "the daily run without the lock" "refused busy"
    touch "$BASE/enough"
    wait "$daily"
    configure MODE=compose "DAILY_AT=$(date -d '+30 minutes' +%H:%M)"
    helper run; expect "shortly before the daily run" quiet_time "$(blocked)"
    ask 1.78.0; round "nothing starts" "refused quiet_time"
    configure MODE=compose "DAILY_AT=$(date -d '-30 minutes' +%H:%M)"
    helper run; expect "nor shortly after" quiet_time "$(blocked)"
    configure MODE=compose "DAILY_AT=$(date -d '+3 hours' +%H:%M)"
    helper run; expect "at any other time it is free" "" "$(blocked)"
    now="$(date +%s)"; for _ in 1 2 3 4 5 6; do echo "$((now - 3600))"; done > "$BASE/private/runs"
    helper run; expect "six runs in a day are enough" rate_limit "$(blocked)"
    expect_true "until a day after the first" \
        '(( $(sed -n "s/^until=//p" "$BASE/status/helper") - now > 80000 ))'

    fresh; touch "$FAKE_DOCKER/rootless"
    run_status helper setup 1000:1000
    expect_status "Docker without root, and another user in the container" 1
    expect_output "and says what it needs" "PUID=0"
    run_status helper setup 0:0
    expect_status "with user 0 it is this one" 0
    expect "who owns the folder" "$(id -u)" "$(stat -c %u "$BASE/request")"

    rm "$BASE/helper.conf"; PATH="$ROOT/scripts/tests/fixtures/update-helper:$PATH" helper setup 0:0 > /dev/null
    expect_true "without settings it writes some that work" \
        'grep -qx MODE=compose "$BASE/helper.conf" && [[ "$(stat -c %a "$BASE/helper.conf")" == 600 ]]'

}

# What the container must not reach.
part_reach() {
    fresh; run_status helper check
    expect_status "everything in order" 0
    refuses() {
        run_status helper check
        expect_status "$1" 1
        expect_output "and says so" "$2"
        helper run
        expect "nothing can be started" setup "$(blocked)"
    }
    mounts "$SCRATCH/app"; refuses "the Compose file in a mounted folder" "lies in it"
    fresh; mounts "$SCRATCH"; refuses "the helper in a mounted folder" "must not see"
    fresh; mounts /; refuses "the whole machine mounted" "must not see"
    fresh; echo "false|/x||$SCRATCH" >> "$FAKE_DOCKER/container/mounts"; refuses "even read-only" "must not see"
    fresh; echo "true|/x|vol|/var/lib/none" >> "$FAKE_DOCKER/container/mounts"; echo "$SCRATCH/app" > "$FAKE_DOCKER/volumes/vol"
    refuses "a volume that stands for the folder" "lies in it"
    fresh; rm "$SCRATCH/app/.env"; mkdir "$SCRATCH/env"; printf '%s' "$SCRATCH/env" > "$FAKE_DOCKER/container/folder"
    mounts "$SCRATCH/env"; refuses "a place where an .env could appear" ".env lies in it"
    # What only Compose knows about is looked at by check, and before each update.
    unsafe() {
        run_status helper check
        expect_status "$1" 1
        expect_output "and says so" "$2"
        ask 1.78.0; round "nothing is updated" "failed setup"
        expect "nor loaded" "" "$(calls)"
    }
    fresh; printf 'services:\n  a:\n    extends: { file: ./config/x.yml }\n' > "$SCRATCH/app/compose.yml"
    unsafe "a Compose file that continues in another" "include or extends"
    fresh; printf '    env_file:\n      - path: %s/app/config/app.env\n' "$SCRATCH" > "$FAKE_DOCKER/container/model"
    unsafe "an env file in a mounted folder" "app.env lies in it"
    fresh; printf 'secrets:\n  s:\n    file: "%s/app/config/key"\n' "$SCRATCH" > "$FAKE_DOCKER/container/model"
    unsafe "a secret in a mounted folder" "key lies in it"
    fresh; printf "      - path: %s/app/config/o'b.env\n" "$SCRATCH" > "$FAKE_DOCKER/container/model"
    unsafe "the same with a quote in its name" "o'b.env lies in it"
    fresh; printf '      - path: "%s/app/config/a\\tb.env"\n' "$SCRATCH" > "$FAKE_DOCKER/container/model"
    unsafe "a path it cannot read" "cannot be checked"
    fresh; printf '# extends: nothing\nservices: {} # include: this\n' > "$SCRATCH/app/compose.yml"; run_status helper check
    expect_status "the words in a comment are fine" 0
    fresh; printf 'compose.yml' > "$FAKE_DOCKER/container/files"; refuses "a path without a beginning" "cannot be checked"
    fresh; chmod 777 "$SCRATCH"; refuses "a folder above that others can change" "move the helper"
    fresh; printf 'env_file: ./a.env\n' >> "$SCRATCH/app/compose.yml"; touch "$FAKE_DOCKER/old-compose"
    unsafe "a Compose too old to list its env files" "too old"
    fresh; ln -s "$SCRATCH/app" "$SCRATCH/link"; mounts "$SCRATCH/link"
    refuses "the same through a link" "lies in it"
    fresh; mounts "$BASE/private"; refuses "the helper's own folder mounted" "must not see"
    fresh; sed -i 's/^false/true/' "$FAKE_DOCKER/container/mounts"; refuses "a status folder it can write" "read-only"
    fresh; echo "true|/config||x" > "$FAKE_DOCKER/container/mounts"; refuses "no folders" "does not have the two folders"
    fresh; chmod 666 "$SCRATCH/app/compose.yml"; refuses "a Compose file anybody can change" "chmod o-w"
    fresh; chmod 664 "$BASE/helper.conf"; refuses "settings others can change" "chmod go-w"
    fresh; configure MODE=compose 'RUN=rm'; refuses "a setting it does not know" "not a setting"
    fresh; configure MODE=script SCRIPT=/missing; refuses "a script that is not there" "missing"
    fresh; touch "$FAKE_DOCKER/container/no-health"; refuses "no health check" "health check"
    fresh; image old "" ""; refuses "an image built here" "names no version"
    fresh; rm -r "$FAKE_DOCKER/container"; refuses "no container" "no container named"
}

# One part in one shell: `update-helper.sh <part> <sh|busybox>`. Without arguments all of them at
# once, each in a run of its own: most of the time goes into waiting.
if [[ $# == 2 ]]; then
    if [[ "$2" == busybox ]]; then
        # Its own applets first, as on a NAS; flock is not in every build.
        APPLETS="$(readlink -f "$(mktemp -d)")"
        trap 'rm -rf "$SCRATCH" "$APPLETS"' EXIT
        for tool in sh awk stat head tail sed grep tr wc date timeout readlink mv rm mkdir sleep cat dirname id sort; do
            ln -s "$(command -v busybox)" "$APPLETS/$tool"
        done
        RUNNER=(env "PATH=$APPLETS:$PATH" "$APPLETS/sh")
        # BusyBox's timeout watches on for up to a second and holds the lock meanwhile.
        # shellcheck disable=SC2329
        helper() {
            [[ ! -f "$BASE/private/helper.lock" ]] || flock -w 5 "$BASE/private/helper.lock" true
            "${RUNNER[@]}" "$BASE/helper.sh" "$@"
        }
    fi
    "part_$1"
    finish_tests "update-helper, $1 under $2"
    exit 0
fi
if command -v shellcheck > /dev/null; then
    cat "$ROOT"/docker/update-helper/*.sh > "$SCRATCH/whole.sh"
    run_status shellcheck -e SC1127 "$SCRATCH/whole.sh"
    expect_status "the four parts as the one script people get" 0
fi
shells=(sh)
if command -v busybox > /dev/null && busybox sh -c true 2> /dev/null; then shells+=(busybox); fi
declare -A pids=()
for shell in "${shells[@]}"; do
    for part in note old_images failures back stopped daily reach; do
        "$0" "$part" "$shell" > "$SCRATCH/$part-$shell" 2>&1 &
        pids["$part-$shell"]=$!
    done
done
for run in "${!pids[@]}"; do
    if wait "${pids[$run]}"; then ok "$run: $(tail -n 1 "$SCRATCH/$run")"; else fail "$run" "$(< "$SCRATCH/$run")"; fi
done
finish_tests update-helper
