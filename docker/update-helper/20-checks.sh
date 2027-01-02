# shellcheck shell=sh disable=SC2034,SC2153,SC2154  # one script with its neighbours; see 10-*.sh

# --- The checks ----------------------------------------------------------------------------------

problem() { CODE=setup; WHY="$*"; return 1; }

read_conf() {
    [ -f "$CONF" ] || { problem "there is no $CONF; run: $SELF setup"; return 1; }
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in '' | '#'*) continue ;; esac
        value=${line#*=}
        case "$line" in
            MODE=*) MODE=$value ;;
            CONTAINER=*) CONTAINER=$value ;;
            SCRIPT=*) SCRIPT=$value ;;
            DAILY_AT=*) DAILY_AT=$value ;;
            REMOVE_OLD=*) REMOVE_OLD=$value ;;
            DOCKER=*) DOCKER=$value ;;
            *) problem "helper.conf: not a setting: $line"; return 1 ;;
        esac
    done < "$CONF"
    printf '%s\n' "$CONTAINER" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9_.-]*$' ||
        { problem "helper.conf: CONTAINER is not a container name"; return 1; }
    case "$MODE" in
        compose) ;;
        script)
            case "$SCRIPT" in /*) ;; *) problem "helper.conf: SCRIPT needs a full path"; return 1 ;; esac
            [ -f "$SCRIPT" ] && [ -x "$SCRIPT" ] ||
                { problem "SCRIPT $SCRIPT is missing or not executable"; return 1; }
            ;;
        *) problem "helper.conf: MODE is compose or script"; return 1 ;;
    esac
    case "$REMOVE_OLD" in yes | no) ;; *) problem "helper.conf: REMOVE_OLD is yes or no"; return 1 ;; esac
    if [ -n "$DAILY_AT" ]; then
        printf '%s\n' "$DAILY_AT" | grep -Eq '^([01][0-9]|2[0-3]):[0-5][0-9]$' ||
            { problem "helper.conf: DAILY_AT is a time such as 05:00"; return 1; }
    fi
}

# Only the person this runs as, or root, may own and change it.
own_only() {
    owner=$(stat -c %u "$1" 2> /dev/null) || { problem "$1 is missing"; return 1; }
    [ "$owner" = 0 ] || [ "$owner" = "$(id -u)" ] ||
        { problem "$1 belongs to user $owner, not to the one this helper runs as"; return 1; }
    case "$(stat -c %a "$1")" in
        *[2367]? | *[2367]) problem "$1 can be changed by others; run: chmod go-w $1"; return 1 ;;
    esac
}

# Whoever can rename a folder further up can put another helper in this one's place. In a folder with
# the sticky bit nobody can.
own_folders() {
    path=$(dirname "$BASE")
    while [ -n "$path" ]; do
        owner=$(stat -c %u "$path" 2> /dev/null)
        case "$(stat -c %a "$path")" in
            1???) ;;
            *[2367]? | *[2367]) owner=others ;;
        esac
        [ "$owner" = 0 ] || [ "$owner" = "$(id -u)" ] || {
            problem "$path can be changed by others; move the helper to a folder only you can change, /opt/rdownloader-update for example"
            return 1
        }
        path=${path%/*}
    done
}

# Paths that say where they lead, so that they can be compared.
full_paths() {
    file=$(printf '%s\n' "$FILES" | grep -v -e '^/' -e '^$' | head -n 1)
    [ -z "$file" ] || problem "the path $file cannot be checked; create the container again with a full path to its Compose file"
}

# A file of yours: it may belong to you, but not everybody on this machine may change it.
not_for_everybody() {
    [ -f "$1" ] || { problem "$1 is missing on this machine"; return 1; }
    for path in "$(readlink -f "$1")" "$(dirname "$(readlink -f "$1")")" "$(dirname "$1")"; do
        case "$(stat -c %a "$path")" in
            *[2367]) problem "$path can be changed by everybody on this machine; run: chmod o-w $path"; return 1 ;;
        esac
    done
}

# The files whose content decides what runs here, one per line.
deciding_files() {
    printf '%s\n' "$SELF" "$CONF"
    if [ "$MODE" = script ]; then
        printf '%s\n' "$SCRIPT"
    fi
    label com.docker.compose.project.config_files | tr ',' '\n'
    label com.docker.compose.project.environment_file | tr ',' '\n'
    folder=$(label com.docker.compose.project.working_dir)
    # Compose reads it as soon as it is there.
    [ -z "$folder" ] || printf '%s\n' "$folder/.env"
}

# Device and inode of each file in FILES and of every folder above it, one per line, then the file:
# the same folder can have two paths, through a link or a second mount.
identities() {
    while IFS= read -r file; do
        [ -n "$file" ] || continue
        set -- /
        for path in "$file" "$(readlink -f "$file")"; do
            while [ -n "$path" ]; do
                set -- "$@" "$path"
                path=${path%/*}
            done
        done
        stat -c %d:%i "$@" 2> /dev/null | while read -r identity; do
            printf '%s|%s\n' "$identity" "$file"
        done
    done << EOF | sort -u
$FILES
EOF
}

# No file in FILES may lie in the folder $1.
outside() {
    same=$(stat -c %d:%i "$1" 2> /dev/null)
    file=
    [ -z "$same" ] || file=$(printf '%s\n' "$IDENTITIES" | sed -n "s/^$same|//p" | head -n 1)
    if [ -z "$file" ]; then
        while IFS= read -r file; do
            for path in "$file" "$(readlink -f "$file")"; do
                case "$path" in "${1%/}" | "${1%/}/"*) break 2 ;; esac
            done
        done << EOF
$FILES
EOF
    fi
    [ -z "$file" ] || problem "the container can write to $1, and $file lies in it"
}

# No deciding file, and nothing of the helper's, may lie in a folder the container can write to.
check_mounts() {
    IDENTITIES=$(identities)
    mounts=$(inspect '{{range .Mounts}}{{.RW}}|{{.Destination}}|{{.Name}}|{{.Source}}{{println}}{{end}}')
    request_seen=
    status_seen=
    while IFS='|' read -r writable inside volume source; do
        [ -n "$source" ] || continue
        source=$(readlink -f "$source" || printf '%s' "$source")
        case "$inside" in
            /update/request)
                [ "$source" = "$BASE/request" ] && [ "$writable" = true ] ||
                    { problem "/update/request has to be $BASE/request"; return 1; }
                request_seen=1
                continue
                ;;
            /update/status)
                [ "$source" = "$STATUS" ] && [ "$writable" = false ] ||
                    { problem "/update/status has to be $STATUS and read-only (:ro)"; return 1; }
                status_seen=1
                continue
                ;;
        esac
        # Not even read-only: the log and the notes in there are nobody else's.
        case "$source/" in
            "$BASE/"*) problem "the container must not see $source"; return 1 ;;
        esac
        case "$BASE/" in
            "${source%/}/"*) problem "the container must not see $BASE, which lies in $source"; return 1 ;;
        esac
        [ "$writable" = true ] || continue
        outside "$source" || return 1
        # A volume can stand for a folder of this machine.
        [ -n "$volume" ] || continue
        folder=$(docker_quick volume inspect -f '{{index .Options "device"}}' "$volume" 2> /dev/null)
        case "$folder" in /*) outside "$(readlink -f "$folder" || printf '%s' "$folder")" || return 1 ;; esac
    done << EOF
$mounts
EOF
    [ -n "$request_seen" ] && [ -n "$status_seen" ] ||
        problem "the container does not have the two folders; see docker/README.md"
}

# What Compose would do has to be what the running container was made with, and nothing it reads on
# the way may be in the container's reach. Asked right before an update and by `check`, not every
# minute.
check_model() {
    [ "$MODE" = compose ] || return 0
    files=$(label com.docker.compose.project.config_files | tr ',' '\n')
    words=
    while IFS= read -r file; do
        # Files that are only named inside other files cannot be listed, so not be checked either.
        text=$(sed 's/^#.*//; s/[[:space:]]#.*//' "$file")
        if printf '%s\n' "$text" | grep -Eq "(^|[^A-Za-z0-9_-])(include|extends)[\"']?[[:space:]]*:"; then
            problem "$file uses include or extends, which cannot be checked; use MODE=script"
            return 1
        fi
        if printf '%s\n' "$text" | grep -Eq "(env_file|label_file)[\"']?[[:space:]]*:"; then words=yes; fi
    done << EOF
$files
EOF
    if ! model=$(compose 60 "config --no-env-resolution $SERVICE" 2>> "$PRIVATE/log"); then
        [ -z "$words" ] ||
            { problem "this Docker Compose is too old to list its env files; update it, or use MODE=script"; return 1; }
        model=$(compose 60 "config $SERVICE" 2>> "$PRIVATE/log") ||
            { problem "Docker Compose cannot read the Compose file; see $PRIVATE/log"; return 1; }
    fi
    # One quoted with escapes in it is left as it is, and refused.
    FILES=$(printf '%s\n' "$model" | awk '{
        sub(/^[ \t]*(- )?((path|file): )?/, "")
        quote = substr($0, 1, 1)
        if ((quote == "\"" || quote == "\047") && substr($0, 2, 1) == "/" && !(quote == "\"" && /\\/)) {
            $0 = substr($0, 2, length($0) - 2)
            if (quote == "\047") gsub(/\047\047/, "\047")
        }
        if (/^\// || /^"\//) print
    }' | sort -u)
    full_paths || return 1
    check_mounts || return 1
    # The settings and variables as well: one that is only set in somebody's shell is missing here,
    # and the new container would have other folders than the old.
    made_with=$(label com.docker.compose.config-hash)
    if [ -z "$made_with" ] ||
        [ "$(compose 60 "config --hash $SERVICE" 2>> "$PRIVATE/log" | awk '{ print $2 }')" != "$made_with" ]; then
        problem "the Compose file does not match the running container. Variables from your shell belong into .env; then run once: docker compose up -d"
        CODE=compose_changed
        return 1
    fi
}

# Everything that has to hold before a run; WHY says what does not.
check_setup() {
    read_conf || return 1
    for tool in flock timeout stat awk readlink "$DOCKER"; do
        command -v "$tool" > /dev/null || { problem "the command $tool is missing"; return 1; }
    done
    own_folders || return 1
    for path in "$BASE" "$PRIVATE" "$STATUS" "$SELF" "$CONF"; do
        own_only "$path" || return 1
    done
    inspect '{{.Id}}' > /dev/null || { problem "Docker knows no container named $CONTAINER"; return 1; }
    FILES=$(deciding_files)
    full_paths || return 1
    while IFS= read -r file; do
        case "$file" in '') continue ;; */.env) [ -e "$file" ] || continue ;; esac
        not_for_everybody "$file" || return 1
    done << EOF
$FILES
EOF
    check_mounts || return 1
    if [ "$MODE" = compose ]; then
        PROJECT=$(label com.docker.compose.project)
        PROJECT_DIR=$(label com.docker.compose.project.working_dir)
        SERVICE=$(label com.docker.compose.service)
        printf '%s\n' "$PROJECT" | grep -Eq '^[a-z0-9][a-z0-9_-]*$' &&
            printf '%s\n' "$SERVICE" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9_.-]*$' &&
            [ -d "$PROJECT_DIR" ] ||
            { problem "$CONTAINER was not created by Docker Compose; use MODE=script"; return 1; }
    fi
    [ -n "$(inspect '{{if .State.Health}}yes{{end}}')" ] ||
        { problem "$CONTAINER has no health check, so nothing can tell whether an update worked"; return 1; }
    is_version "$(running_version)" ||
        problem "the running image names no version; it has to be a published one, 1.76 or newer"
}
