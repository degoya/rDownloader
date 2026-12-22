#!/usr/bin/env bash
#
# release.yml's `publish` runs `rd-pack` with the update key, so it takes only the file its job
# built (RD-1620-19), as release-plugins.yml's `sign` does (scripts/tests/ci-plugins.sh). First
# the way of the digest through the two workflows, then the step itself, its `run:` block taken
# out of release.yml and run in a scratch directory: the right file, another one, no digest.
#
#   scripts/tests/release-packager.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"
RELEASE="$ROOT/.github/workflows/release.yml"
PLUGINS="$ROOT/.github/workflows/release-plugins.yml"
CANDIDATE="$ROOT/.github/workflows/release-candidate.yml"
STEP="Check the packager and set it aside"

# The lines of the step called $2 in workflow $1, up to the next step or comment beside it.
step_of() {
    awk -v name="      - name: $2" '
        $0 == name { inside = 1; next }
        inside && /^ {0,6}[^ ]/ { exit }
        inside { print }
    ' "$1"
}

expect "release-plugins.yml puts out what its packager job measured" \
    "value: \${{ jobs.packager.outputs.sha256 }}" \
    "$(sed -n '/^    outputs:/,/^permissions:/p' "$PLUGINS" | grep -A2 '^      packager-sha256:' | sed -n 's/^ *\(value: .*\)/\1/p')"
expect "publish compares with that" "PACKAGER_SHA256: \${{ needs.plugins.outputs.packager-sha256 }}" \
    "$(step_of "$RELEASE" "$STEP" | sed -n 's/^ *\(PACKAGER_SHA256: .*\)/\1/p')"
expect "publish needs the job that puts it out" "yes" \
    "$(grep -qE '^    needs: \[.*\bplugins\b.*\]' <<< "$(sed -n '/^  publish:/,/^    steps:/p' "$RELEASE")" && echo yes || echo no)"
# Only this step names the downloaded file; everything after it runs the copy it set aside.
expect "nothing but the step touches the download" "" \
    "$(grep -v '^ *#' "$RELEASE" | grep -F 'packager/rd-pack' | grep -vxF "$(step_of "$RELEASE" "$STEP")" || true)"

# release-candidate.yml goes the same way before the tag: the same digest, the same step.
expect "the candidate run checks it with the same step" "$(step_of "$RELEASE" "$STEP")" \
    "$(step_of "$CANDIDATE" "$STEP")"
expect_true "its packager comes from the release's own workflow, alone" \
    '[[ "$(sed -n "/^  plugins:/,/^  packager-check:/p" "$CANDIDATE")" == *"uses: ./.github/workflows/release-plugins.yml"*"packager-only: true"* ]]'
expect "and the release itself leaves nothing out" "" "$(grep -n 'packager-only' "$RELEASE" || true)"

step_of "$RELEASE" "$STEP" | awk 'run { sub(/^ {10}/, ""); print } /^ +run: \|$/ { run = 1 }' > "$SCRATCH/step.sh"
expect_true "the step has a script" '[[ -s "$SCRATCH/step.sh" ]]'
# As the runner starts a `shell: bash` step, in a directory with the download; $1 is the digest.
take() {
    rm -rf "$SCRATCH/temp"
    mkdir -p "$SCRATCH/temp/packager"
    echo "the packager" > "$SCRATCH/temp/packager/rd-pack"
    run_status env RUNNER_TEMP="$SCRATCH/temp" PACKAGER_SHA256="$1" \
        bash --noprofile --norc -eo pipefail "$SCRATCH/step.sh"
}
digest="$(echo "the packager" | sha256sum | cut -c1-64)"
take "$digest"
expect_status "the file its job built" 0
expect_true "is set aside, executable" '[[ -x "$SCRATCH/temp/rd-pack" ]]'
for bad in "$(echo another | sha256sum | cut -c1-64)" "" "${digest:0:63}" "$digest
$digest"; do
    take "$bad"
    expect_status "refused with the digest '${bad:0:12}' (${#bad} characters)" 1
    expect_true "and not set aside" '[[ ! -e "$SCRATCH/temp/rd-pack" ]]'
done

finish_tests "release-packager"
