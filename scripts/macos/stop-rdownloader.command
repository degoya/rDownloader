#!/usr/bin/env bash
set -u

BASE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
RUN_DIR="${BASE_DIR}/run"
MODE="${1:-all}"
# Seconds until a process is ended by force. The service saves its queue first and ends by itself
# within STOP_DEADLINE (crates/rdownloader/src/serve_stop.rs); scripts/tests/stop-wait.sh holds
# this number above it.
SERVICE_WAIT=70
CAPTURE_WAIT=10

case "${MODE}" in
    all|server|capture) ;;
    *) echo "Usage: $(basename "$0") [all|server|capture]" >&2; exit 2 ;;
esac

process_matches() {
    local pid="$1" executable="$2" command
    kill -0 "${pid}" 2>/dev/null || return 1
    command="$(ps -p "${pid}" -o command= 2>/dev/null)" || return 1
    case "${command}" in
        "${executable}"|"${executable} "*) return 0 ;;
        *) return 1 ;;
    esac
}

find_process() {
    local executable="$1" pid command
    while read -r pid command; do
        case "${command}" in
            "${executable}"|"${executable} "*) printf '%s\n' "${pid}"; return 0 ;;
        esac
    done < <(ps -ax -o pid= -o command= 2>/dev/null)
    return 1
}

stop_process() {
    local binary="$1" executable="${BASE_DIR}/$1" pid_file="${RUN_DIR}/$1.pid"
    local wait_seconds="$2" purpose="$3" pid="" waited
    if [[ -f "${pid_file}" ]]; then
        pid="$(tr -d '[:space:]' < "${pid_file}")"
        if [[ ! "${pid}" =~ ^[0-9]+$ ]] || ! process_matches "${pid}" "${executable}"; then pid=""; fi
    fi
    if [[ -z "${pid}" ]]; then pid="$(find_process "${executable}" || true)"; fi
    if [[ -z "${pid}" ]]; then
        echo "${binary} is not running."
        rm -f "${pid_file}"
        return 0
    fi
    kill -TERM "${pid}" 2>/dev/null || true
    echo "Waiting for ${binary} to ${purpose}, ${wait_seconds} seconds at most ..."
    for ((waited = 1; waited <= wait_seconds; waited++)); do
        if ! kill -0 "${pid}" 2>/dev/null; then
            echo "${binary} stopped."
            rm -f "${pid_file}"
            return 0
        fi
        sleep 1
        if ((waited % 10 == 0 && waited < wait_seconds)); then
            echo "Still waiting for ${binary} (${waited} of ${wait_seconds} seconds) ..."
        fi
    done
    echo "${binary} did not stop within ${wait_seconds} seconds; ending it now."
    kill -KILL "${pid}" 2>/dev/null || true
    rm -f "${pid_file}"
    echo "${binary} terminated forcefully."
}

if [[ "${MODE}" == all || "${MODE}" == capture ]]; then stop_process rdownloader-capture "${CAPTURE_WAIT}" stop; fi
if [[ "${MODE}" == all || "${MODE}" == server ]]; then stop_process rdownloader "${SERVICE_WAIT}" "save its queue and stop"; fi
