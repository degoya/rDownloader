#!/usr/bin/env bash
#
# The release candidate's run whose binaries release.yml takes over (RD-1520-08), as the line
# `run-id=<id>` for $GITHUB_OUTPUT; `run-id=` when there is none, and release.yml builds them.
#
# The release chain exports its candidate as the very commit it tags afterwards
# (scripts/export-public.sh --candidate), so the binding is the commit itself: a run of
# release-candidate.yml counts when it was dispatched on exactly the tag's commit, ended green, and
# still holds every archive release-binaries.yml makes, none of them expired (three days). Same
# commit means the same tree and the same build stamp, so the archives are the ones `build` would
# make; repro.yml rebuilds the published Linux binary from the tag and compares.
#
# A trial of the release profile (release-candidate.yml's `codegen-units`, RD-1560-30) is never a
# candidate: its run name says `(trial`, and its binaries are not the profile release.yml builds.
#
# Anything else — no such run, an expired archive, an API that does not answer — is no candidate:
# release.yml then builds as before, which costs time and nothing else. So this script ends with
# exit 0 whenever it could ask, and names its reason as a notice in the run.
#
#   GH_TOKEN=… scripts/release-candidate-run.sh <owner/repo> <40-hex commit> >> "$GITHUB_OUTPUT"
set -euo pipefail

# release-binaries.yml's archives; scripts/tests/release-candidate-run.sh holds the two lists together.
RD_CANDIDATE_ARTIFACTS=(
    unpacked-rdownloader-linux-x86_64
    unpacked-rdownloader-linux-aarch64
    unpacked-rdownloader-windows-x86_64
    unpacked-rdownloader-macos-x86_64
    unpacked-rdownloader-macos-aarch64
)

repo="${1:-}"
sha="${2:-}"
if [[ ! "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ || ! "$sha" =~ ^[0-9a-f]{40}$ ]]; then
    echo "usage: scripts/release-candidate-run.sh <owner/repo> <40-hex commit>" >&2
    exit 2
fi

none() {
    echo "::notice::no release candidate to take over ($1); release.yml builds the binaries itself" >&2
    echo "run-id="
    exit 0
}

runs="$(gh api "repos/$repo/actions/workflows/release-candidate.yml/runs?head_sha=$sha&event=workflow_dispatch&status=success&per_page=20" \
    --jq ".workflow_runs[] | select(.head_sha == \"$sha\" and .conclusion == \"success\" and ((.display_title // \"\") | contains(\"(trial\") | not)) | .id")" \
    || none "the runs of release-candidate.yml could not be read"
[[ -n "$runs" ]] || none "no green release-candidate.yml run on ${sha:0:12}"

# Newest first, as the API lists them.
while read -r id; do
    [[ "$id" =~ ^[0-9]+$ ]] || continue
    if ! names="$(gh api "repos/$repo/actions/runs/$id/artifacts?per_page=100" \
        --jq '.artifacts[] | select(.expired | not) | .name')"; then
        echo "run $id: its artifacts could not be read" >&2
        continue
    fi
    missing=()
    for artifact in "${RD_CANDIDATE_ARTIFACTS[@]}"; do
        grep -qxF "$artifact" <<< "$names" || missing+=("$artifact")
    done
    if [[ ${#missing[@]} -eq 0 ]]; then
        echo "::notice::taking the binaries over from release-candidate.yml run $id on ${sha:0:12}" >&2
        echo "run-id=$id"
        exit 0
    fi
    echo "run $id: missing or expired ${missing[*]}" >&2
done <<< "$runs"
none "no green run on ${sha:0:12} still holds all ${#RD_CANDIDATE_ARTIFACTS[@]} archives"
