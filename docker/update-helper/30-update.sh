# shellcheck shell=sh disable=SC2034,SC2153,SC2154  # one script with its neighbours; see 10-*.sh

# --- When a run may start --------------------------------------------------------------------------

# Sets BLOCKED and UNTIL while no run may start.
check_time() {
    BLOCKED=
    UNTIL=
    # shellcheck disable=SC2046
    set -- $(date '+%s %H %M %S')
    at=$1
    if [ -n "$DAILY_AT" ]; then
        hour=${DAILY_AT%:*}
        minute=${DAILY_AT#*:}
        since=$(((${2#0} * 3600 + ${3#0} * 60 + ${4#0} - ${hour#0} * 3600 - ${minute#0} * 60 + 86400) % 86400))
        if [ "$since" -lt "$QUIET_AROUND" ]; then
            BLOCKED=quiet_time
            UNTIL=$((at + QUIET_AROUND - since))
        elif [ "$since" -ge "$((86400 - QUIET_AROUND))" ]; then
            BLOCKED=quiet_time
            UNTIL=$((at + 86400 - since + QUIET_AROUND))
        fi
    fi
    [ -z "$BLOCKED" ] && [ -f "$PRIVATE/runs" ] || return 0
    UNTIL=$(awk -v now="$at" -v gap="$RUN_GAP" -v most="$RUNS_PER_DAY" '
        $1 > now - 86400 && $1 <= now { runs[++n] = $1 }
        END {
            free = 0
            if (n > 0) free = runs[n] + gap
            if (n >= most && runs[n - most + 1] + 86400 > free) free = runs[n - most + 1] + 86400
            if (free > now) print free
        }' "$PRIVATE/runs")
    [ -z "$UNTIL" ] || BLOCKED=rate_limit
}

# Whether the person's own script runs already, started by somebody who does not take the lock.
script_runs() {
    [ "$MODE" = script ] || return 1
    # From a file: a command line of its own would name the script, too.
    printf '%s\n' "$SCRIPT" > "$PRIVATE/script" || return 1
    cat /proc/[0-9]*/cmdline 2> /dev/null | tr '\0' '\n' | grep -Fxq -f "$PRIVATE/script"
}

# The lock the daily run takes as well, on descriptor 8. Held by what this helper starts, too, so
# an update that outlives the helper keeps it.
take_update_lock() {
    exec 8> "$PRIVATE/update.lock"
    lock_until=$(($(now) + $1))
    until flock -n 8 && ! script_runs; do
        flock -u 8
        [ "$(now)" -lt "$lock_until" ] || return 1
        beat busy
        sleep "$POLL"
    done
}

# --- The note ------------------------------------------------------------------------------------

# Gives the note a second name in the helper's own folder and reads it once into a copy: the
# container can neither swap what was checked nor point the helper at another file. A folder gets no
# second name, so it stays where it is: nothing the container still holds open is ever moved in here
# or removed with what is in it, or it could put a link into its way.
read_request() {
    rm -f "$PRIVATE/note" "$PRIVATE/request"
    ln "$BASE/request/update" "$PRIVATE/note" 2> /dev/null
    linked=$?
    rm -f "$BASE/request/update" 2> /dev/null
    if [ "$linked" != 0 ] || [ -L "$PRIVATE/note" ] || [ ! -f "$PRIVATE/note" ]; then
        rm -f "$PRIVATE/note"
        return 1
    fi
    head -c 1025 "$PRIVATE/note" > "$PRIVATE/request"
    rm -f "$PRIVATE/note"
    [ "$(wc -c < "$PRIVATE/request")" -le 1024 ] || return 1
    {
        IFS= read -r first && IFS= read -r second && IFS= read -r third || return 1
        IFS= read -r more && return 1
        [ -z "${more:-}" ] || return 1
    } < "$PRIVATE/request"
    printf '%s\n' "$first" | grep -Eq '^id=[0-9a-f]{32}$' || return 1
    printf '%s\n' "$second" | grep -Eq '^at=[1-9][0-9]{9}$' || return 1
    is_version "${third#version=}" && [ "$third" = "version=${third#version=}" ] || return 1
    ID=${first#id=}
    ASKED=${second#at=}
    TARGET=${third#version=}
}

# --- The update ----------------------------------------------------------------------------------

keep_beating() {
    (
        exec 8>&- 9>&- > /dev/null 2>&1
        beat_until=$(($(now) + BEAT_LIMIT))
        while kill -0 "$$" && [ "$(now)" -lt "$beat_until" ]; do
            beat busy
            sleep "$BEAT"
        done
    ) &
    BEATING=$!
}

stop_beating() {
    [ -n "${BEATING:-}" ] || return 0
    kill "$BEATING" 2> /dev/null
    wait "$BEATING" 2> /dev/null
    BEATING=
}

run_script() {
    log "starting $SCRIPT"
    # Without the helper's own lock, which must not outlive it.
    # shellcheck disable=SC2086
    timeout $KILL "$RUN_LIMIT" "$SCRIPT" < /dev/null >> "$PRIVATE/log" 2>&1 9>&-
    code=$?
    log "$SCRIPT ended with $code"
    case "$code" in
        0) ;;
        124 | 137 | 143) report failed script_timeout; return ;;
        *) report failed script_failed; return ;;
    esac
    if ! wait_healthy; then
        report failed not_healthy
    elif reaches "$(running_version)" "$TARGET"; then
        report "done"
    else
        report failed version_unchanged
    fi
}

# The id behind the name the helper keeps an image under; empty without one.
kept_image() { docker_quick image inspect -f '{{.Id}}' "$KEPT_IMAGE" 2> /dev/null; }

# Gives the old image that name. The one which had it is noted: nobody needs it once an update has
# worked, and nothing else of this helper's is ever removed.
keep_old() {
    kept_before=$(kept_image)
    docker_quick tag "$old" "$KEPT_IMAGE" >> "$PRIVATE/log" 2>&1 || return 1
    [ -z "$kept_before" ] || [ "$kept_before" = "$old" ] ||
        printf '%s\n' "$kept_before" >> "$PRIVATE/superseded"
}

# Removes the images noted by keep_old, each only without a name and without a container, a stopped
# one included. Never by force: Docker itself refuses one that is in use. What cannot be removed
# stays, is logged, and is no fault of the update.
remove_superseded() {
    [ -f "$PRIVATE/superseded" ] || return 0
    if [ "$REMOVE_OLD" = yes ]; then
        running=$(inspect '{{.Image}}')
        kept=$(kept_image)
        while IFS= read -r image; do
            case "$image" in '' | "$running" | "$kept") continue ;; esac
            # Without an answer it stays.
            names=$(docker_quick image inspect -f '{{len .RepoTags}}' "$image" 2> /dev/null) || continue
            users=$(docker_quick ps --all --quiet --filter "ancestor=$image" 2> /dev/null) || continue
            if [ -n "$running" ] && [ "$names" = 0 ] && [ -z "$users" ] &&
                docker_quick image rm --no-prune "$image" >> "$PRIVATE/log" 2>&1; then
                log "removed $image, kept for the update before"
            else
                log "left $image, kept for the update before: it has a name or a container"
            fi
        done < "$PRIVATE/superseded"
    fi
    rm -f "$PRIVATE/superseded"
}

updated() {
    report "done"
    remove_superseded
}

recreate() { compose "$START_LIMIT" "up --detach --no-deps --no-build --pull never $SERVICE" >> "$PRIVATE/log" 2>&1; }

never_started() {
    case "$(inspect '{{.Image}} {{.State.StartedAt}}')" in
        "$old "* | *" 0001-"*) return 0 ;;
    esac
    return 1
}

run_compose() {
    if ! check_model; then
        log "$WHY"
        report failed "$CODE"
        return
    fi
    reference=$(inspect '{{.Config.Image}}')
    old=$(inspect '{{.Image}}')
    if ! compose "$PULL_LIMIT" "pull --quiet $SERVICE" >> "$PRIVATE/log" 2>&1; then
        report failed pull_failed
        return
    fi
    offered=$(image_label "$reference" org.opencontainers.image.version)
    if ! is_version "$offered" || ! reaches "$offered" "$TARGET"; then
        # A fixed version or digest in the Compose file is the person's; it is said, not changed.
        case "${reference##*/}" in
            *@* | *:v[0-9]* | *:[0-9]*) report failed version_pinned ;;
            *) report failed not_published ;;
        esac
        return
    fi
    # What was loaded can be newer than what was asked for.
    if failed_before "$offered"; then
        report failed failed_before
        return
    fi
    schema_before=$(image_label "$old" net.rdownloader.schema)
    schema_after=$(image_label "$reference" net.rdownloader.schema)
    if ! keep_old; then
        report failed start_failed
        return
    fi
    if recreate && wait_healthy && reaches "$(running_version)" "$TARGET"; then
        updated
        return
    fi
    if [ "$(inspect '{{.Image}}')" = "$old" ] && healthy; then
        report failed start_failed
        return
    fi
    # A container that never started has not touched the database: a port that is taken, a full disk.
    # Without an answer it counts as started.
    reason=not_healthy
    if never_started; then
        # Docker can still be at it when Compose has given up; ask again once it is stopped.
        docker_quick stop "$CONTAINER" >> "$PRIVATE/log" 2>&1
        ! never_started || reason=start_failed
    fi
    if [ "$reason" = start_failed ]; then
        :
    elif [ -z "$schema_before" ] || [ "$schema_before" != "$schema_after" ]; then
        # The old version cannot open a database the new one has changed.
        report failed schema_changed
        return
    fi
    report rolling_back
    [ "$reason" = start_failed ] || printf '%s\n' "$offered" >> "$PRIVATE/failed"
    if docker_quick tag "$KEPT_IMAGE" "$reference" >> "$PRIVATE/log" 2>&1 && recreate && wait_healthy; then
        report rolled_back "$reason"
    else
        report failed rollback_failed
    fi
}

failed_before() { [ -f "$PRIVATE/failed" ] && grep -Fxq "$1" "$PRIVATE/failed"; }

# Carries out one note, or says why not.
handle_request() {
    ID=
    TARGET=
    FROM=$(running_version)
    STARTED=$(now)
    if ! read_request; then
        rm -f "$PRIVATE/request"
        ID=
        TARGET=
        report refused bad_request
        return
    fi
    if [ -f "$PRIVATE/ids" ] && grep -Fxq "$ID" "$PRIVATE/ids"; then
        report refused replayed
        return
    fi
    { tail -n 199 "$PRIVATE/ids" 2> /dev/null; printf '%s\n' "$ID"; } > "$PRIVATE/ids.new" &&
        mv -f "$PRIVATE/ids.new" "$PRIVATE/ids"
    if [ "$ASKED" -gt "$((STARTED + 60))" ] || [ "$ASKED" -lt "$((STARTED - REQUEST_AGE))" ]; then
        report refused expired
        return
    fi
    if [ -n "$BLOCKED" ]; then
        report refused "$BLOCKED"
        return
    fi
    # From here on somebody has to say how it ended, even when this helper does not get to it.
    : > "$PRIVATE/running"
    report waiting
    if ! take_update_lock "$LOCK_WAIT"; then
        report refused busy
        return
    fi
    # The wait can have reached the daily run's time, and the daily run the wanted version.
    check_time
    if [ -n "$BLOCKED" ]; then
        report refused "$BLOCKED"
        return
    fi
    before=$FROM
    FROM=$(running_version)
    if ! newer "$TARGET" "$FROM"; then
        if newer "$TARGET" "$before"; then
            FROM=$before
            report "done"
        else
            report refused not_newer
        fi
        return
    fi
    if failed_before "$TARGET"; then
        report refused failed_before
        return
    fi
    { tail -n 49 "$PRIVATE/runs" 2> /dev/null; now; } > "$PRIVATE/runs.new" &&
        mv -f "$PRIVATE/runs.new" "$PRIVATE/runs"
    # BusyBox's timeout knows -k since 2021.
    if timeout -k 1 5 true 2> /dev/null 8>&- 9>&-; then KILL="-k 30"; fi
    TIMED="timeout $KILL 60"
    report running
    keep_beating
    "run_$MODE"
    stop_beating
    TIMED=
}

# Reads the last run back from the status file, which only this helper writes.
load_run() {
    ID=$(status_value id)
    TARGET=$(status_value target)
    FROM=$(status_value from)
    STARTED=$(status_value started)
}

# A run whose helper is gone: the machine or the helper stopped in the middle of it. Fails while
# what it started still runs.
finish_interrupted() {
    [ -f "$PRIVATE/running" ] || return 0
    take_update_lock 0 || return 1
    flock -u 8
    load_run
    rm -f "$PRIVATE/running"
    if is_version "$TARGET" && healthy && reaches "$(running_version)" "$TARGET"; then
        updated
    else
        report failed interrupted
    fi
}

# A new version may only have needed longer, for a large database for example.
finish_late() {
    [ "$(status_value state)" = failed ] || return 0
    case "$(status_value reason)" in not_healthy | schema_changed | interrupted) ;; *) return 0 ;; esac
    load_run
    if is_version "$TARGET" && healthy && reaches "$(running_version)" "$TARGET"; then
        updated
    fi
}
