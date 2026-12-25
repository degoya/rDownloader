#!/usr/bin/env bash
#
# The release chain with --push alone (RD-1520-07): build-linux, build-windows, verify-artifacts
# and smoke are release-candidate.yml's on GitHub, dispatched by `public-ci`, and the tag waits for
# its green of exactly the tagged tree. --push --local keeps them here; without --push nothing
# changes. Checked here, compiling nothing:
#
# - --plan names the four steps as GitHub's with --push, and as local ones with --push --local
#   and without --push;
# - the evidence gate does not ask for their markers with --push alone, and does with --local;
# - `tag` refuses a tree release-candidate.yml was not green for, and a green of the tree before
#   the bump, and tags with a green of the tree itself;
# - `sign-plugins` with --push alone signs nothing: it refuses a plugin changed under a signed
#   version (build-plugins.sh --list-unbumped) and passes otherwise;
# - scripts/release-start.sh hands --push and --push --local on to the pipeline, and drops a
#   --local without --push.
#
# The pipeline is sourced with RELEASE_PIPELINE_LIB=1 from a scratch copy, as in
# scripts/tests/release-web-dist.sh.
#
#   scripts/tests/release-github.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRATCH="$(mktemp -d)"
trap 'rm -rf "$SCRATCH"' EXIT
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
TREE="$SCRATCH/tree"
mkdir -p "$TREE/scripts/lib"
cp "$ROOT/scripts/release-pipeline.sh" "$ROOT/scripts/release-start.sh" "$TREE/scripts/"
cp "$ROOT/scripts/lib/"{lock,lanes,build-slots,machine,verified,verified-ci,jobs,public-ci,public-ci-rerun,release-tag,release-evidence,release-lanes,release-refs,release-steps-build,release-steps-publish,workspace-version,inert-paths}.sh "$TREE/scripts/lib/"

# tag-release.sh tags; build-plugins.sh --list-unbumped prints $FAKE_UNBUMPED.
cat > "$TREE/scripts/tag-release.sh" <<'EOF'
#!/bin/sh
git tag "v$1" && echo "tagged v$1"
EOF
cat > "$TREE/scripts/build-plugins.sh" <<'EOF'
#!/bin/sh
[ "$1" = --list-unbumped ] || { echo "signed everything" ; exit 0; }
[ -z "${FAKE_UNBUMPED:-}" ] || echo "$FAKE_UNBUMPED"
EOF
chmod +x "$TREE/scripts/tag-release.sh" "$TREE/scripts/build-plugins.sh"

printf '/artifacts\n' > "$TREE/.gitignore"
echo 'version = "9.9.8"' > "$TREE/notes.txt"
git init -q -b development "$TREE"
git -C "$TREE" add -A
git -C "$TREE" commit -q -m "before the bump"
BEFORE="$(git -C "$TREE" rev-parse 'HEAD^{tree}')"
echo 'version = "9.9.9"' > "$TREE/notes.txt"
git -C "$TREE" commit -q -am "release 9.9.9"
TAGGED="$(git -C "$TREE" rev-parse 'HEAD^{tree}')"

GITHUB_STEPS=(build-linux build-windows verify-artifacts smoke)
plan() { run_status "$TREE/scripts/release-pipeline.sh" 9.9.9 --plan "$@"; }
# Sourced in a subshell of its own: the pipeline's `exit` must end the case, not this script.
in_pipeline() {
    local flags="$1"; shift
    run_status bash -c "cd '$TREE'; RELEASE_PIPELINE_LIB=1 source scripts/release-pipeline.sh 9.9.9 $flags > /dev/null; $*"
}

# --- the plan -----------------------------------------------------------------------------------

plan --push
expect_status "--plan --push" 0
expect_output "says the packages and the smoke are GitHub's" "packages and smoke on GitHub (--local: here)"
for id in "${GITHUB_STEPS[@]}"; do
    expect_output "$id is release-candidate.yml's" "  - $id (skipped: release-candidate.yml on GitHub, in public-ci)"
done
expect_output "sign-plugins only checks the unbumped plugins" "  - sign-plugins (only --list-unbumped: release.yml signs)"
expect_output "public-ci dispatches the candidate workflow" "  - public-ci (with release-candidate.yml, whose green the tag needs)"

for flags in "--push --local" ""; do
    # shellcheck disable=SC2086  # the flags are words
    plan $flags
    expect_status "--plan ${flags:-without --push}" 0
    expect_true "${flags:-no --push}: the packages are built here" \
        "[[ \"\$output\" == *'  - build-linux'* && \"\$output\" != *'release-candidate.yml on GitHub'* ]]"
    expect_true "${flags:-no --push}: sign-plugins signs" "[[ \"\$output\" == *'  - sign-plugins'$'\n'* ]]"
done

# --- the evidence gate --------------------------------------------------------------------------

# shellcheck disable=SC2016  # expanded in the sourced pipeline
in_pipeline --push 'printf "%s\n" "${GATE_REQUIRES[@]}"'
for id in "${GITHUB_STEPS[@]}"; do
    expect_true "--push: the gate does not ask for $id" "[[ \"\$output\" != *$'\n'$id$'\n'* && \"\$output\" != $id$'\n'* ]]"
done
expect_output "--push: it still asks for the test" "test"
for flags in "--push --local" ""; do
    # shellcheck disable=SC2016  # expanded in the sourced pipeline
    in_pipeline "$flags" 'printf "%s\n" "${GATE_REQUIRES[@]}"'
    for id in "${GITHUB_STEPS[@]}"; do
        expect_output "${flags:-no --push}: the gate asks for $id" "$id"
    done
done
in_pipeline --push 'rd_release_on_github smoke && echo github || echo here'
expect_output "--push: the main loop skips smoke" "github"
in_pipeline '--push --local' 'rd_release_on_github smoke && echo github || echo here'
expect_output "--push --local: it runs smoke" "here"

# --- the tag ------------------------------------------------------------------------------------

in_pipeline --push step_tag
expect_status "--push: no tag without a green of release-candidate.yml" 1
expect_output "naming the workflow and the tree" "refusing to tag: release-candidate.yml is not green for tree ${TAGGED:0:12}"
expect "and no tag was made" "" "$(git -C "$TREE" tag)"

in_pipeline --push "rd_record_ci '$TREE' '$BEFORE' release-candidate.yml"
in_pipeline --push step_tag
expect_status "a green of the tree before the bump: still no tag (the binaries report the version)" 1
expect "no tag" "" "$(git -C "$TREE" tag)"

in_pipeline --push "rd_record_ci '$TREE' '$TAGGED' release-candidate.yml"
in_pipeline --push step_tag
expect_status "a green of the tagged tree: tagged" 0
expect_output "naming the green" "release-candidate.yml is green for tree ${TAGGED:0:12}"
expect "the tag" "v9.9.9" "$(git -C "$TREE" tag)"
git -C "$TREE" tag -d v9.9.9 > /dev/null

rm -f "$(git -C "$TREE" rev-parse --git-common-dir)/rd-verified-ci"
in_pipeline '--push --local' step_tag
expect_status "--push --local: the tag needs no candidate green (the packages were built here)" 0
git -C "$TREE" tag -d v9.9.9 > /dev/null

# --- sign-plugins -------------------------------------------------------------------------------

in_pipeline --push step_sign_plugins
expect_status "--push: no plugin changed under a signed version" 0
expect_output "release.yml signs from the tag" "release.yml signs them from the tag"
run_status bash -c "export FAKE_UNBUMPED=rd-plugin-demo; cd '$TREE'
    RELEASE_PIPELINE_LIB=1 source scripts/release-pipeline.sh 9.9.9 --push > /dev/null; step_sign_plugins"
expect_status "a plugin changed under a signed version: refused" 1
expect_output "naming it" "rd-plugin-demo"

# --- release-start hands the flags on -----------------------------------------------------------

mkdir -p "$SCRATCH/bin" "$SCRATCH/run"
printf '#!/bin/sh\nexit 0\n' > "$SCRATCH/bin/pnpm"
printf '#!/bin/sh\nexit 0\n' > "$TREE/scripts/check.sh"
printf '#!/bin/sh\necho "pipeline: $*"\n' > "$TREE/scripts/release-pipeline.sh"
chmod +x "$SCRATCH/bin/pnpm" "$TREE/scripts/check.sh" "$TREE/scripts/release-pipeline.sh"
start_chain() {
    run_status env PATH="$SCRATCH/bin:$PATH" RD_RELEASE_RUN_DIR="$SCRATCH/run" \
        "$TREE/scripts/release-start.sh" --chain 9.9.9 "$@"
}
start_chain --push
expect_output "--push reaches the pipeline" "pipeline: 9.9.9 --push"$'\n'
start_chain --push --local
expect_output "--push --local reaches it" "pipeline: 9.9.9 --push --local"
start_chain --local
expect_output "--local without --push is dropped" "pipeline: 9.9.9"$'\n'

finish_tests release-github
