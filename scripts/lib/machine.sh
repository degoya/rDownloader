#!/usr/bin/env bash
# shellcheck shell=bash
#
# Values that belong to one machine - where a signing key lies, which directory the build cache
# shares - and so not into a public file (RD-1620-23). A variable of the environment wins; without
# one, `private/machine.sh` of the main checkout says it, and the public export has no `private/`.
#
#     source "$ROOT/scripts/lib/machine.sh"
#     KEY="$(rd_machine_value RDOWNLOADER_PLUGIN_KEY)"     # empty when nobody set it
#
# Read in a subshell: nothing else the file sets reaches the caller.

rd_machine_value() {
    local name="$1" file
    if [[ -n "${!name:-}" ]]; then
        printf '%s\n' "${!name}"
        return 0
    fi
    file="$(dirname "${BASH_SOURCE[0]}")/../../private/machine.sh"
    [[ -f "$file" ]] || return 0
    # shellcheck disable=SC1090 # not in the public tree
    (source "$file" && printf '%s\n' "${!name:-}")
}
