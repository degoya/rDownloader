# shellcheck shell=sh disable=SC2034,SC2153,SC2154  # one script with its neighbours; see 10-*.sh

# --- The commands ----------------------------------------------------------------------------------

run() {
    [ -d "$PRIVATE" ] && [ -d "$STATUS" ] || { echo "run: $SELF setup" >&2; exit 1; }
    exec 9> "$PRIVATE/helper.lock"
    # Another round is still at work, and says so itself.
    flock -n 9 || exit 0
    trap 'stop_beating' EXIT
    trap 'exit 143' TERM INT HUP
    trim_log
    rm -f "$STATUS"/.helper.* "$STATUS"/.run.*
    if ! check_setup; then
        if [ "$WHY" != "$(cat "$PRIVATE/problem" 2> /dev/null)" ]; then
            log "not ready: $WHY"
            printf '%s\n' "$WHY" > "$PRIVATE/problem"
        fi
        # In the middle of an update the container can be missing; that is no fault of the setup.
        if [ -f "$PRIVATE/running" ] && [ -n "$(status_value id)" ]; then
            load_run
            rm -f "$PRIVATE/running"
            report failed interrupted
        fi
        beat setup
        return
    fi
    rm -f "$PRIVATE/problem"
    if ! finish_interrupted; then
        beat busy
        return
    fi
    finish_late
    check_time
    if [ -e "$BASE/request/update" ] || [ -L "$BASE/request/update" ]; then
        handle_request
        rm -f "$PRIVATE/running"
        check_time
    fi
    beat "$BLOCKED" "$UNTIL"
}

setup() {
    owner=${1:-}
    [ ! -f "$CONF" ] || read_conf || { echo "$WHY" >&2; exit 1; }
    if [ -z "$owner" ]; then
        environment=$(inspect '{{range .Config.Env}}{{println .}}{{end}}')
        uid=$(printf '%s\n' "$environment" | sed -n 's/^PUID=//p' | head -n 1)
        gid=$(printf '%s\n' "$environment" | sed -n 's/^PGID=//p' | head -n 1)
        owner="$uid:$gid"
    fi
    # Rootless Docker: user 0 in the container is the person this runs as, and any other one is a
    # number this helper has no rights over.
    case "$(docker_quick info -f '{{.SecurityOptions}}' 2> /dev/null)" in
        *name=rootless*)
            [ "${owner%:*}" = 0 ] || {
                echo "This Docker runs without root. The container needs PUID=0, PGID=0 and RDOWNLOADER_ALLOW_ROOT=1: in there that is your own user." >&2
                exit 1
            }
            owner="$(id -u):$(id -g)"
            ;;
    esac
    printf '%s\n' "$owner" | grep -Eq '^[0-9]+:[0-9]+$' || {
        echo "Which user does the container run as? Say it: $SELF setup 1000:1000 (its PUID and PGID)" >&2
        exit 1
    }
    mkdir -p "$BASE/request" "$STATUS" "$PRIVATE" &&
        chmod 755 "$BASE" "$STATUS" "$SELF" && chmod 700 "$BASE/request" "$PRIVATE" &&
        chown "$owner" "$BASE/request" || exit 1
    if [ ! -f "$CONF" ]; then
        cat > "$CONF" << 'EOF'
# rDownloader's update helper. Lines starting with # are ignored.

# compose: load the new image and recreate the container with Docker Compose.
# script:  run your own update script instead (SCRIPT below), without arguments.
MODE=compose
CONTAINER=rdownloader

#SCRIPT=/root/update-rdownloader.sh

# Only when something else updates the container every day and does not take the lock described in
# the manual: the time it starts. The helper then starts nothing for an hour before and after.
#DAILY_AT=05:00

# After an update that worked, remove the image this helper had kept for the one before. no leaves it.
#REMOVE_OLD=no

# Where Docker lies, when it is in none of the usual folders.
#DOCKER=/usr/local/bin/docker
EOF
    fi
    chmod 600 "$CONF" || exit 1
    cat << EOF
Ready. Next:
1. Look through $CONF
2. Give the container both folders, under "volumes:" in the Compose file, and recreate it:
      - $BASE/request:/update/request
      - $STATUS:/update/status:ro
3. $SELF check
4. Let your schedule start this every minute: $SELF run
EOF
}

check() {
    if ! check_setup || ! check_model; then
        echo "Not ready: $WHY" >&2
        exit 1
    fi
    echo "Everything is in order. $CONTAINER runs $(running_version)."
    check_time
    [ -z "$BLOCKED" ] || echo "An update can start again at $(date -d "@$UNTIL" '+%H:%M' 2> /dev/null || echo "$UNTIL") ($BLOCKED)."
}

case "${1:-}" in
    run) run ;;
    check) check ;;
    setup) setup "${2:-}" ;;
    *) echo "usage: $0 setup [UID:GID] | check | run" >&2; exit 2 ;;
esac
