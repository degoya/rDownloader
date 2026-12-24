#!/usr/bin/env bash
#
# The service under the unit `rdownloader autostart install` writes, with a real systemd user
# session (RD-1650-07): it loads and starts, "Restart now" brings it back within 30 seconds, an
# update goes through and a broken one is taken back with the service still in its unit, and
# `systemctl --user stop` leaves it off.
#
# Usage, on an account made for it (a virtual machine, a CI runner), never on one in use: it
# registers, starts, stops and removes `rdownloader.service` of that account.
#   RD_DISPOSABLE_ACCOUNT=1 crates/rdownloader/tests/own-autostart-systemd.sh \
#       <old-binary> <old-version> <new-binary> <new-version>
#
# The two builds are the ones scripts/self-update-smoke.sh takes. The updates are handed over as
# there, by this script and not by the service, whose hand-over needs a signed manifest: the
# updater starts in a scope as `rd_update::install::user_unit` starts it, and that module's tests
# hold the call itself.
set -euo pipefail

[[ $# -eq 4 && "${RD_DISPOSABLE_ACCOUNT:-}" == 1 ]] || {
    echo "usage: RD_DISPOSABLE_ACCOUNT=1 $0 <old-binary> <old-version> <new-binary> <new-version>" >&2
    exit 2
}
OLD_BINARY="$1" OLD_VERSION="$2" NEW_BINARY="$3" NEW_VERSION="$4"
UNIT=rdownloader.service
BASE=http://127.0.0.1:8710
PASSWORD=own-autostart-smoke-password
UNIT_FILE="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/$UNIT"

[[ "$(systemctl --user show --property LoadState --value "$UNIT")" == not-found ]] || {
    echo "!! this account has a $UNIT already; nothing was done" >&2
    exit 2
}
! curl -s --max-time 3 "$BASE/" > /dev/null || {
    echo "!! something answers on $BASE already; nothing was done" >&2
    exit 2
}

WORK="$(mktemp -d)"
INSTALL="$WORK/Portable 100% O'Reilly"
DATA="$INSTALL/data"
JAR="$WORK/cookies"

clean_up() {
    systemctl --user stop "$UNIT" 2> /dev/null || true
    "$INSTALL/rdownloader" autostart remove > /dev/null 2>&1 || true
    systemctl --user reset-failed "$UNIT" 2> /dev/null || true
}
trap clean_up EXIT

fail() {
    echo "!! $*" >&2
    systemctl --user status --no-pager "$UNIT" >&2 || true
    for log in "$UNIT_FILE" "$DATA/update/updater.log" "$DATA/update/journal.json" "$INSTALL/logs/rdownloader.err.log"; do
        [[ -f "$log" ]] && { echo "--- $log" >&2; tail -n 60 "$log" >&2; }
    done
    exit 1
}

field() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]] or "")' "$1" "$2" 2> /dev/null; }
main_pid() { systemctl --user show --property MainPID --value "$UNIT"; }

# The service answers as version $1 within $2 seconds, as the program of its unit and as another
# process than $3.
await_unit() {
    local want="$1" seconds="$2" before="${3:-0}" pid seen=""
    for _ in $(seq 1 "$seconds"); do
        pid="$(main_pid)"
        if [[ "$pid" != 0 && "$pid" != "$before" && "$(field "$DATA/local-control.json" pid)" == "$pid" ]]; then
            seen="$(curl -fsS --max-time 3 "$BASE/api/v1/health" 2> /dev/null \
                | python3 -c 'import json, sys; print(json.load(sys.stdin)["version"])' 2> /dev/null || true)"
            [[ "$seen" == "$want" ]] && return 0
        fi
        sleep 1
    done
    fail "the unit does not run $want after $seconds seconds (main process $(main_pid), '${seen:-no answer}')"
}

restart_now() {
    local before
    before="$(main_pid)"
    curl -fsS -c "$JAR" -H 'Content-Type: application/json' -d "{\"password\":\"$PASSWORD\"}" \
        "$BASE/api/v1/auth/login" > /dev/null || fail "the sign-in was refused"
    curl -fsS -b "$JAR" -X POST -H 'Content-Type: application/json' -d '{}' \
        "$BASE/api/v1/system/restart" > /dev/null || fail "the restart was refused"
    await_unit "$1" 30 "$before"
}

# Packs program $1 as version $2 and runs the updater for it; prints the updater's exit code.
update_to() {
    local program="$1" target="$2" from="$3" folder="$WORK/$2" archive="$WORK/rdownloader-$2.tar.gz"
    local token copy code=0
    mkdir -p "$folder/plugins" "$DATA/update/updater"
    cp "$program" "$folder/rdownloader"
    printf '%s\n' "$target" > "$folder/VERSION.txt"
    printf 'readme\n' > "$folder/README.md"
    printf 'licence\n' > "$folder/LICENSE"
    tar -C "$folder" -czf "$archive" LICENSE README.md VERSION.txt plugins rdownloader
    token="$(field "$DATA/local-control.json" token)"
    copy="$(curl -fsS -X POST -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
        -d "{\"target_version\":\"$target\"}" "$BASE/api/v1/system/update/prepare" \
        | python3 -c 'import json, sys; print(json.load(sys.stdin)["database_copy"]["path"])')" \
        || fail "the backup before the update was refused"
    python3 - "$archive" "$INSTALL" "$copy" "$from" "$target" "$(main_pid)" <<'PY'
import datetime, hashlib, json, os, sys
archive, install, copy, source, target, pid = sys.argv[1:]
data = os.path.join(install, "data")
body = open(archive, "rb").read()
now = datetime.datetime.now(datetime.timezone.utc).isoformat()
plan = {
    "kind": "portable", "from_version": source, "target_version": target, "artifact": archive,
    "sha256": hashlib.sha256(body).hexdigest(), "size": len(body), "install_dir": install,
    "executable": "rdownloader", "data_dir": data, "database": data + "/rdownloader.sqlite3",
    "database_copy": os.path.join(install, copy), "service_pid": int(pid),
    "service_args": ["serve"], "service_cwd": install, "health_timeout_secs": 60,
    "previous_installer": None,
}
journal = {
    "plan": plan, "phase": "handed", "entries": [], "replaced": [], "new_started": False,
    "start_attempts": 0, "reason": None, "detail": None, "started_at": now, "updated_at": now,
    "cleaned": False,
}
with open(data + "/update/journal.json", "w") as handle:
    json.dump(journal, handle)
PY
    cp "$INSTALL/rdownloader" "$DATA/update/updater/rdownloader-updater"
    (cd "$INSTALL" && RDOWNLOADER_USER_UNIT="$UNIT" systemd-run --user --scope --quiet --collect -- \
        "$DATA/update/updater/rdownloader-updater" apply-update --journal "$DATA/update/journal.json") \
        >> "$DATA/update/updater.log" 2>&1 || code=$?
    printf '%s\n' "$code"
}

echo "==> the unit loads and starts the service"
mkdir -p "$INSTALL/plugins" "$INSTALL/logs"
cp "$OLD_BINARY" "$INSTALL/rdownloader"
printf '%s\n' "$OLD_VERSION" > "$INSTALL/VERSION.txt"
printf 'readme\n' > "$INSTALL/README.md"
"$INSTALL/rdownloader" autostart install
[[ "$(systemctl --user show --property LoadState --value "$UNIT")" == loaded ]] || fail "systemd refuses the unit"
systemctl --user start "$UNIT"
await_unit "$OLD_VERSION" 60
curl -fsS -c "$JAR" -H 'Content-Type: application/json' -d "{\"password\":\"$PASSWORD\"}" \
    "$BASE/api/v1/auth/setup" > /dev/null || fail "the setup was refused"

echo "==> restart now"
restart_now "$OLD_VERSION"

echo "==> an update, and a restart of the new version"
before="$(main_pid)"
code="$(update_to "$NEW_BINARY" "$NEW_VERSION" "$OLD_VERSION")"
[[ "$code" == 0 ]] || fail "the update ended with $code, not 0"
await_unit "$NEW_VERSION" 10 "$before"
[[ "$(field "$DATA/update/journal.json" phase)" == verified ]] || fail "the update is not verified"
restart_now "$NEW_VERSION"

echo "==> an update that does not start is taken back"
printf '#!/bin/sh\nexit 3\n' > "$WORK/broken"
chmod +x "$WORK/broken"
before="$(main_pid)"
code="$(update_to "$WORK/broken" 99.0.0 "$NEW_VERSION")"
[[ "$code" == 2 ]] || fail "the broken update ended with $code, not 2"
await_unit "$NEW_VERSION" 10 "$before"
[[ "$(field "$DATA/update/journal.json" phase)" == rolled_back ]] || fail "the update is not rolled back"

echo "==> a stopped service stays off"
systemctl --user stop "$UNIT"
for _ in $(seq 1 15); do
    [[ "$(systemctl --user show --property ActiveState --value "$UNIT")" == inactive ]] \
        || fail "the stopped service is not off"
    sleep 1
done
echo "==> all requested checks passed"
