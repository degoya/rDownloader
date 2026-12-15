#!/usr/bin/env bash
#
# `scripts/release-channels.sh stores-gate` against scratch repositories (RD-1580-05): the
# stores get the newest plain tag only, and only an extension that differs from the one of the
# release before — every file below extension/ by its content, the manifest without its version
# line, and the root's LICENSE, which the build copies into the packages. A release whose
# extension changed in nothing but that line submits nothing and says so;
# a changed file, a new one, a removed one or another manifest line submits; the first release
# submits; a release before that cannot be fetched submits with a warning. The checkout is one
# commit deep and holds no tag, as the job's is.
#
# Pure bash and git. check.sh runs it when scripts/ change, and under --full.
#
#   scripts/tests/release-channels-stores.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
SOURCE="$SCRATCH/source"
git init -q -b main "$SOURCE"
mkdir -p "$SOURCE/extension/src" "$SOURCE/crates"
echo "the licence" > "$SOURCE/LICENSE"
manifest() { printf '{\n  "manifest_version": 3,\n  "name": "%s",\n  "version": "%s",\n  "action": {}\n}\n' "${2:-rDownloader}" "$1" > "$SOURCE/extension/manifest.base.json"; }
# One release: the manifest at version $1, whatever else the caller changed, tagged v$1.
release() {
    manifest "$1" "${2:-rDownloader}"
    echo "$1" > "$SOURCE/crates/version"
    git -C "$SOURCE" add --all
    git -C "$SOURCE" commit -q -m "release $1"
    git -C "$SOURCE" tag "v$1"
}
# The job's checkout of tag $1: one commit, no tags, `origin` the repository. Then the gate.
gate_at() {
    rm -rf "$SCRATCH/checkout" "$SCRATCH/output"
    git clone -q --depth=1 --no-tags --branch "$1" "file://$SOURCE" "$SCRATCH/checkout" 2> /dev/null
    run_status bash -c "cd '$SCRATCH/checkout' && REF_NAME='$1' GITHUB_OUTPUT='$SCRATCH/output' '$ROOT/scripts/release-channels.sh' stores-gate"
    submit="$(cat "$SCRATCH/output" 2> /dev/null || true)"
}

echo "one" > "$SOURCE/extension/src/background.js"
release 1.0.0
gate_at v1.0.0
expect "the first release goes to the stores" "0 submit=true" "$status $submit"

release 1.1.0
gate_at v1.1.0
expect "a release whose extension changed in its version line alone submits nothing" "0 submit=false" "$status $submit"
expect_output "and says which release it equals" \
    "::notice::the extension of v1.1.0 is the one of v1.0.0 but for its version; nothing is submitted"

echo "two" > "$SOURCE/extension/src/background.js"
release 1.2.0
gate_at v1.2.0
expect "a changed file submits" "0 submit=true" "$status $submit"
expect_output "naming the release it was compared with" "the extension changed since v1.1.0:"
expect_output "and the file" "extension/src/background.js"

gate_at v1.1.0
expect "a tag that is not the newest submits nothing, as before" "0 submit=false" "$status $submit"
expect_output "for that reason" "v1.1.0 is not the newest release tag (v1.2.0)"

echo "popup" > "$SOURCE/extension/src/popup.js"
release 1.3.0
gate_at v1.3.0
expect "a new file submits" "0 submit=true" "$status $submit"
git -C "$SOURCE" rm -q extension/src/popup.js
release 1.4.0
gate_at v1.4.0
expect "a removed file submits" "0 submit=true" "$status $submit"
release 1.5.0 "rDownloader Next"
gate_at v1.5.0
expect "another line of the manifest submits" "0 submit=true" "$status $submit"
chmod +x "$SOURCE/extension/src/background.js"
release 1.6.0 "rDownloader Next"
gate_at v1.6.0
expect "a changed file mode submits" "0 submit=true" "$status $submit"

# The LICENSE is in both packages, from outside extension/: a release that changes it alone submits.
echo "the licence, amended" > "$SOURCE/LICENSE"
release 1.7.0 "rDownloader Next"
gate_at v1.7.0
expect "a changed LICENSE submits" "0 submit=true" "$status $submit"
expect_output "and is named" "LICENSE"
echo "elsewhere" > "$SOURCE/crates/other"
release 1.8.0 "rDownloader Next"
gate_at v1.8.0
expect "a change elsewhere in the tree does not" "0 submit=false" "$status $submit"

# Two releases without a change in a row, and v1.10.0 after v1.9.0: the one before is by version.
release 1.9.0 "rDownloader Next"
release 1.10.0 "rDownloader Next"
gate_at v1.10.0
expect "the release before v1.10.0 is v1.9.0, and equal to it" "0 submit=false" "$status $submit"
expect_output "by name" "is the one of v1.9.0 but for its version"

# A pre-release tag between them is no release before.
echo "beta" > "$SOURCE/extension/src/background.js"
manifest 1.11.0 "rDownloader Next"; git -C "$SOURCE" commit -q -a -m beta; git -C "$SOURCE" tag v1.11.0-beta.1
echo "two" > "$SOURCE/extension/src/background.js"
release 1.11.0 "rDownloader Next"
gate_at v1.11.0
expect "a pre-release in between is not what the release is compared with" "0 submit=false" "$status $submit"
expect_output "but the plain tag before" "is the one of v1.10.0 but for its version"

# The release before cannot be fetched: git fails for `fetch` alone.
mkdir -p "$SCRATCH/bin"
real_git="$(command -v git)"
printf '#!/usr/bin/env bash\n[[ "$1" != fetch ]] || exit 128\nexec "%s" "$@"\n' "$real_git" > "$SCRATCH/bin/git"
chmod +x "$SCRATCH/bin/git"
rm -rf "$SCRATCH/checkout" "$SCRATCH/output"
git clone -q --depth=1 --no-tags --branch v1.11.0 "file://$SOURCE" "$SCRATCH/checkout" 2> /dev/null
run_status bash -c "cd '$SCRATCH/checkout' && PATH='$SCRATCH/bin':\$PATH REF_NAME=v1.11.0 GITHUB_OUTPUT='$SCRATCH/output' '$ROOT/scripts/release-channels.sh' stores-gate"
expect "a release before that cannot be fetched: the stores get the release" "0 submit=true" "$status $(cat "$SCRATCH/output")"
expect_output "with a warning" "::warning::the extension of v1.10.0 could not be read; the stores get v1.11.0 unseen"

# What is compared, on this repository itself: its manifest's version line is not in it.
state="$(cd "$ROOT" && scripts/release-channels.sh extension-state HEAD)"
expect_true "this repository's extension state holds its files" 'grep -q "extension/build.mjs" <<< "$state"'
expect_true "and the LICENSE the build copies" 'grep -q -P "\tLICENSE$" <<< "$state"'
expect_true "which the build still takes from the root" \
    'grep -q "cpSync(join(root, .\.\.., .LICENSE.)" "$ROOT/extension/build.mjs"'
# The build reaches out of extension/ twice: for the LICENSE and for where it writes. A third
# place is a file the comparison does not see yet.
expect "and the build reads nothing else from outside extension/" "2" \
    "$(grep -c "join(root, '\.\.'" "$ROOT/extension/build.mjs")"
expect "and no version line of the manifest" "" "$(grep -E '^ *"version":' <<< "$state" || true)"
expect_true "but its other lines" 'grep -q "\"manifest_version\"" <<< "$state"'

finish_tests "release-channels-stores"
