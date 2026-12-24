#!/usr/bin/env bash
#
# Whatever stops the service waits at least as long as the service may take (RD-1650-21). The
# limit is STOP_DEADLINE in crates/rdownloader/src/serve_stop.rs; every launcher and container
# file below names a number of its own, and this test holds them against it. The Unix stop script
# is also run, against a stand-in that needs longer than ten rounds of waiting.
#
# Pure bash. check.sh runs it when scripts/ change, and under --full.
#
#   scripts/tests/stop-wait.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

# The first number `sed` expression $2 finds in file $1; 0 when there is none.
number_in() {
    local found
    found="$(sed -nE "$2" "$ROOT/$1" | head -n 1)"
    echo "${found:-0}"
}

deadline="$(number_in crates/rdownloader/src/serve_stop.rs \
    's/^const STOP_DEADLINE: .*from_secs\(([0-9]+)\);$/\1/p')"
expect_true "the service's own limit is readable" "(( deadline > 0 ))"

while read -r file expression; do
    waits="$(number_in "$file" "$expression")"
    expect_true "$file waits ${waits} s, longer than the service's ${deadline} s" "(( waits > deadline ))"
done <<'PLACES'
scripts/linux/stop-rdownloader.sh s/^SERVICE_WAIT=([0-9]+)$/\1/p
scripts/macos/stop-rdownloader.command s/^SERVICE_WAIT=([0-9]+)$/\1/p
scripts/windows/stop-rdownloader.bat s/^set "SERVICE_WAIT=([0-9]+)".*$/\1/p
docker/compose.yml s/^    stop_grace_period: ([0-9]+)s$/\1/p
packaging/truenas/compose.yml s/^    stop_grace_period: ([0-9]+)s$/\1/p
packaging/unraid/rdownloader.xml s/^.*--stop-timeout ([0-9]+).*$/\1/p
docker/README.md s/^.*--stop-timeout ([0-9]+).*$/\1/p
README.md s/^.*--stop-timeout ([0-9]+).*$/\1/p
PLACES

work="$(mktemp -d)"
service=""
cleanup() {
    if [[ -n "$service" ]]; then kill -KILL "$service" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

# A `sleep` for the script that passes a second in a fraction of one.
real_sleep="$(command -v sleep)"
mkdir "$work/bin" "$work/run"
printf '#!/bin/sh\nexec "%s" 0.05\n' "$real_sleep" > "$work/bin/sleep"
chmod +x "$work/bin/sleep"
cp "$ROOT/scripts/linux/stop-rdownloader.sh" "$work/"
# The stand-in is bash under the service's name, so `ps` shows the path the script looks for.
cp "$(command -v bash)" "$work/rdownloader"

# Starts the stand-in, which answers a stop request with the shell commands $1.
start_service() {
    rm -f "$work/ready"
    "$work/rdownloader" -c "trap '$1' TERM; : > '$work/ready'; while :; do '$real_sleep' 0.02; done" &
    service=$!
    until [[ -e "$work/ready" ]]; do "$real_sleep" 0.02; done
}

start_service "'$real_sleep' 1; : > '$work/saved'; exit 0"
run_status env PATH="$work/bin:$PATH" "$work/stop-rdownloader.sh" server
expect_status "a service that takes its time is stopped" 0
expect_output "the script says what it waits for" "Waiting for rdownloader to save its queue and stop"
expect_output "and that it ended by itself" "rdownloader stopped."
expect_true "the service got to the end of its stop" "[[ -e '$work/saved' ]]"
wait "$service" 2>/dev/null || true
service=""

start_service ":"
run_status env PATH="$work/bin:$PATH" "$work/stop-rdownloader.sh" server
expect_output "a service that never ends is announced before it is ended" "ending it now"
ended=0
wait "$service" 2>/dev/null || ended=$?
expect "and it was ended by force" 137 "$ended"
service=""

finish_tests "stop-wait"
