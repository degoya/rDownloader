#!/bin/sh
#
# rDownloader's update helper: runs on the machine that runs Docker, once a minute, and carries
# out the update somebody asked for in rDownloader's web interface.
#
# rDownloader has no access to Docker. It can only leave a small note in a folder: an id, the
# time and the version. This script reads the note, runs the steps configured HERE, and writes
# how it went into a second folder, which rDownloader can only read. Whatever is in the note is
# compared, never run. How to set it up: docker/README.md, "Updating from the interface".
#
#   rdownloader-update-helper.sh setup [UID:GID]   create the folders and the configuration
#   rdownloader-update-helper.sh check             say whether everything is in order
#   rdownloader-update-helper.sh run               one round; this is what the schedule starts
#
# The folder this script lies in holds everything:
#
#   helper.conf   what to do; readable and writable by its owner only
#   request/      mounted into the container as /update/request
#   status/       mounted into the container as /update/status, read-only
#   private/      the locks, the log and what the helper remembers; never mounted
#
# That folder must not lie inside a folder the container can write to, and neither may the
# Compose files or your own script: whoever can change those decides what runs here. The helper
# checks it before every run and refuses otherwise.
#
# POSIX sh with the tools a NAS has: docker, flock, timeout, stat, awk.
# In the repository it lies in four parts, docker/update-helper/*.sh; the image holds them as one file.
# shellcheck disable=SC2034  # used by the other parts
set -u
umask 022
PATH="$PATH:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
export PATH
# A caller's Docker or Compose settings must not redirect what runs here.
unset DOCKER_HOST DOCKER_CONTEXT COMPOSE_FILE COMPOSE_PROJECT_NAME COMPOSE_PROFILES COMPOSE_ENV_FILES

# What this script and rDownloader agree on: the note, the status files and their words.
PROTOCOL=1
# Seconds.
REQUEST_AGE=600   # a note older than this is not carried out any more
LOCK_WAIT=480     # how long to wait for the daily run to end
RUN_GAP=900       # between two runs
RUN_LIMIT=2700    # your own script
PULL_LIMIT=1500   # loading the image; with the way there and back it all stays under QUIET_AROUND
START_LIMIT=300   # stopping the old container and starting the new one
HEALTH_LIMIT=600  # until the new version has to answer
QUIET_AROUND=3600 # before and after the time in DAILY_AT
BEAT=30           # how often a running update says that it still runs
BEAT_LIMIT=4500   # longer than any run may take: from then on it is silent
POLL=5
RUNS_PER_DAY=6
LOG_BYTES=262144

SELF=$(readlink -f "$0") || exit 1
BASE=$(dirname "$SELF")
PRIVATE="$BASE/private"
STATUS="$BASE/status"
CONF="$BASE/helper.conf"
KEPT_IMAGE="rdownloader-previous:kept"

DOCKER=docker
MODE=compose
CONTAINER=rdownloader
SCRIPT=
DAILY_AT=
REMOVE_OLD=yes
WHY=
CODE=setup
KILL=
TIMED=

now() { date +%s; }

log() {
    printf '%s %s\n' "$(date '+%Y-%m-%d %H:%M:%S')" "$*" >> "$PRIVATE/log"
}

trim_log() {
    [ -f "$PRIVATE/log" ] || return 0
    if [ "$(wc -c < "$PRIVATE/log")" -gt "$LOG_BYTES" ]; then
        tail -c "$((LOG_BYTES / 2))" "$PRIVATE/log" > "$PRIVATE/log.new" &&
            mv -f "$PRIVATE/log.new" "$PRIVATE/log"
    fi
}

# --- What rDownloader reads ----------------------------------------------------------------------

# The sign of life: whether an update could start now, or the word for why not and until when.
beat() {
    printf 'protocol=%s\nseen=%s\nblocked=%s\nuntil=%s\n' "$PROTOCOL" "$(now)" "${1:-}" "${2:-}" \
        > "$STATUS/.helper.$$" && mv -f "$STATUS/.helper.$$" "$STATUS/helper"
}

# How the last requested update stands. Fixed words only: the output of a script can hold secrets
# and stays in private/log.
report() {
    printf 'id=%s\nstate=%s\nreason=%s\nfrom=%s\ntarget=%s\nstarted=%s\nat=%s\n' \
        "$ID" "$1" "${2:-}" "$FROM" "$TARGET" "$STARTED" "$(now)" \
        > "$STATUS/.run.$$" && mv -f "$STATUS/.run.$$" "$STATUS/run"
    log "update $ID to ${TARGET:-?}: $1${2:+ ($2)}"
}

status_value() {
    [ -f "$STATUS/run" ] || return 0
    sed -n "s/^$1=//p" "$STATUS/run" | head -n 1
}

# --- Versions ------------------------------------------------------------------------------------

is_version() {
    printf '%s\n' "$1" | grep -Eq '^[0-9]{1,5}\.[0-9]{1,5}\.[0-9]{1,5}(-beta\.[0-9]{1,5})?$'
}

# Whether version $1 is newer than $2 (`newer`) or not older than it (`reaches`). A beta is older
# than its release.
compare() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        n = split(a, x, /[.-]/); m = split(b, y, /[.-]/)
        for (i = 1; i <= 3; i++) if (x[i] + 0 != y[i] + 0) { print (x[i] + 0 > y[i] + 0) ? 1 : -1; exit }
        p = (n > 3) ? x[5] + 0 : 1000000; q = (m > 3) ? y[5] + 0 : 1000000
        print (p > q) ? 1 : (p < q) ? -1 : 0
    }'
}
newer() { [ "$(compare "$1" "$2")" = 1 ]; }
reaches() { [ "$(compare "$1" "$2")" != -1 ]; }

# --- Docker --------------------------------------------------------------------------------------

# With a time limit during an update only: BusyBox's `timeout` leaves a watcher behind for up to a
# second, and a round asks some twenty times. Outside one, a Docker that hangs keeps this round,
# and rDownloader sees no sign of life.
# Never with the locks: a call that hangs must not hold them once the helper is gone.
docker_quick() {
    # shellcheck disable=SC2086
    $TIMED "$DOCKER" "$@" 8>&- 9>&-
}
inspect() { docker_quick inspect --type container -f "$1" "$CONTAINER" 2> /dev/null; }
label() { inspect "{{index .Config.Labels \"$1\"}}"; }
image_label() {
    docker_quick image inspect -f "{{index .Config.Labels \"$2\"}}" "$1" 2> /dev/null
}

# The image's own labels, not what the program in the container says about itself.
running_version() { image_label "$(inspect '{{.Image}}')" org.opencontainers.image.version; }

healthy() {
    [ "$(inspect '{{.State.Status}} {{if .State.Health}}{{.State.Health.Status}}{{end}}')" = "running healthy" ]
}

wait_healthy() {
    wait_until=$(($(now) + HEALTH_LIMIT))
    while ! healthy; do
        [ "$(now)" -lt "$wait_until" ] || return 1
        sleep "$POLL"
    done
}

# Docker Compose for the project the container belongs to, exactly as it was created: its name,
# folder and files come from the labels Compose itself put on the container. The words are this
# script's own, so splitting them is safe. Without the helper's own lock, which must not outlive it.
compose() (
    limit=$1
    words=$2
    set -f
    set --
    while IFS= read -r file; do
        [ -n "$file" ] && set -- "$@" --file "$file"
    done << EOF
$(label com.docker.compose.project.config_files | tr ',' '\n')
EOF
    while IFS= read -r file; do
        [ -n "$file" ] && set -- "$@" --env-file "$file"
    done << EOF
$(label com.docker.compose.project.environment_file | tr ',' '\n')
EOF
    exec 9>&-
    # shellcheck disable=SC2086
    exec timeout $KILL "$limit" "$DOCKER" compose --project-name "$PROJECT" \
        --project-directory "$PROJECT_DIR" "$@" $words
)
