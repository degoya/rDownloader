#!/usr/bin/env bash
#
# The build arguments a container image is labelled with (RD-1760-04): the version it holds and the
# newest database migration in it. The update helper on the machine that runs Docker reads both:
# the version to know what it loaded, the migration to know whether the old image can still open
# the database after a failed start (docker/update-helper).
#
#   scripts/image-labels.sh     # prints them; in a workflow also the step output `args`
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
version="$("$ROOT/scripts/set-version.sh")"
# The newest number, and all names: a migration that came later with a smaller number counts, too.
migrations="$(find "$ROOT/crates/rd-db/migrations" -name '[0-9]*_*.sql' -printf '%f\n' | LC_ALL=C sort)"
newest="${migrations##*$'\n'}"
[[ -n "$version" && "$newest" =~ ^([0-9]+)_ ]] || { echo "!! no version or no migration found" >&2; exit 1; }
args="RD_IMAGE_VERSION=${version}"$'\n'"RD_IMAGE_SCHEMA=${BASH_REMATCH[1]}-$(sha256sum <<< "$migrations" | cut -c1-12)"
echo "$args"
if [[ -n "${GITHUB_OUTPUT:-}" ]]; then
    printf 'args<<EOF\n%s\nEOF\n' "$args" >> "$GITHUB_OUTPUT"
fi
